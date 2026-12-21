//! Applying the plan's indexers, download clients (D35, step 11e) and
//! connections (D37, step 13c), then the release profiles that name
//! indexers (D40) and the remote path mappings (D41).
//!
//! Sonarr's settings go through the same reading and validation as a save
//! through the API (`read_fields`, then the implementation's validator):
//! a setting Sonarr stored as an enum name (`"last"`) becomes the field's
//! option value, and settings Denkeeper rejects are reported, not saved.
//! Keys and passwords come over as they are: never logged.

use std::collections::HashMap;

use denkeeper_db::connections::{self, ConnectionDefinition};
use denkeeper_db::downloads::{self, DownloadClientDefinition};
use denkeeper_db::indexers::{self, IndexerDefinition};
use denkeeper_db::sqlx::PgPool;
use denkeeper_provider::{FieldDefinition, SettingsFailure, read_fields};
use serde_json::{Map, Value};

use super::apply_settings::{IdMap, ImportLog};
use super::dry_run::ImportError;
use super::import_plan::{Action, ImportPlan};
use super::sonarr_model::{SonarrData, SonarrProvider, SonarrReleaseProfile};

/// Adds the download clients, then the indexers (which may name a client).
pub async fn apply_providers(
    pool: &PgPool,
    data: &SonarrData,
    plan: &ImportPlan,
    ids: &IdMap,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let mut clients = HashMap::new();
    let mut indexer_ids = HashMap::new();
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
            &implementation.fields(denkeeper_profiles::Library::Series),
            |settings| implementation.validate(denkeeper_profiles::Library::Series, settings),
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
        match downloads::insert_download_client(
            pool,
            denkeeper_profiles::Library::Series,
            &definition,
            None,
        )
        .await
        {
            Ok(id) => {
                clients.insert(client.id, id);
                log.done(format!("Download client {} added", client.name));
            }
            Err(error) => log.failed(format!("download client {}: {error}", client.name)),
        }
    }
    // Indexers may name a client Denkeeper already had under that name.
    let existing = downloads::download_clients(pool, denkeeper_profiles::Library::Series).await?;
    for client in &data.download_clients {
        if !clients.contains_key(&client.id)
            && let Some(row) = existing
                .iter()
                .find(|row| row.definition.name.eq_ignore_ascii_case(&client.name))
        {
            clients.insert(client.id, row.id);
        }
    }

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
            &implementation.fields(denkeeper_profiles::Library::Series),
            |settings| implementation.validate(denkeeper_profiles::Library::Series, settings),
        ) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("indexer {}: {reason}", indexer.name));
                continue;
            }
        };
        let download_client_id = match indexer.download_client_id {
            None => None,
            Some(sonarr_client) => match clients.get(&sonarr_client) {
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
            season_search_maximum_single_episode_age: indexer
                .season_search_maximum_single_episode_age
                .max(0),
            download_client_id,
            tags: tags(indexer, ids),
        };
        match indexers::insert_indexer(pool, denkeeper_profiles::Library::Series, &definition, None)
            .await
        {
            Ok(id) => {
                indexer_ids.insert(indexer.id, id);
                log.done(format!("Indexer {} added", indexer.name));
            }
            Err(error) => log.failed(format!("indexer {}: {error}", indexer.name)),
        }
    }
    // Release profiles may name an indexer Denkeeper already had.
    for row in indexers::indexers(pool, denkeeper_profiles::Library::Series).await? {
        if let Some(indexer) = data
            .indexers
            .iter()
            .find(|indexer| indexer.name.eq_ignore_ascii_case(&row.definition.name))
        {
            indexer_ids.entry(indexer.id).or_insert(row.id);
        }
    }
    apply_connections(pool, data, plan, ids, log).await;
    apply_release_profiles(pool, data, plan, ids, &indexer_ids, log).await;
    apply_import_lists(pool, data, plan, ids, log).await;
    for (exclusion, item) in data
        .import_list_exclusions
        .iter()
        .zip(&plan.import_list_exclusions)
    {
        if item.action != Action::Create {
            continue;
        }
        match denkeeper_db::import_lists::insert_exclusion(
            pool,
            Some(exclusion.tvdb_id),
            None,
            &item.name,
        )
        .await
        {
            Ok(_) => log.done(format!("Import list exclusion {} added", item.name)),
            Err(error) => log.failed(format!("import list exclusion {}: {error}", item.name)),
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
    Ok(())
}

/// Import lists (D45) come over without the test a save through the API
/// runs: a list Sonarr kept is the user's.
async fn apply_import_lists(
    pool: &PgPool,
    data: &SonarrData,
    plan: &ImportPlan,
    ids: &IdMap,
    log: &mut ImportLog,
) {
    for (list, item) in data.import_lists.iter().zip(&plan.import_lists) {
        if item.action != Action::Create {
            continue;
        }
        let Some(implementation) =
            denkeeper_importlists::find_implementation(&list.provider.implementation)
        else {
            continue;
        };
        let settings = match settings(&list.provider, &implementation.fields(), |settings| {
            implementation.validate(settings)
        }) {
            Ok(settings) => settings,
            Err(reason) => {
                log.failed(format!("import list {}: {reason}", list.provider.name));
                continue;
            }
        };
        let Some(quality_profile_id) = ids.quality_profiles.get(&list.quality_profile_id).copied()
        else {
            log.failed(format!(
                "import list {}: its quality profile wasn't imported",
                list.provider.name
            ));
            continue;
        };
        let definition = denkeeper_db::import_lists::ImportListDefinition {
            name: list.provider.name.clone(),
            implementation: implementation.implementation.to_owned(),
            config_contract: implementation.config_contract.to_owned(),
            settings,
            enable_automatic_add: list.enable_automatic_add,
            search_for_missing_episodes: list.search_for_missing_episodes,
            should_monitor: list.should_monitor.to_owned(),
            monitor_new_items: list.monitor_new_items.to_owned(),
            quality_profile_id,
            series_type: list.series_type.to_owned(),
            season_folder: list.season_folder,
            root_folder_path: crate::disk::clean_path(&list.root_folder_path),
            tag_existing: "none".to_owned(),
            language_id: 1,
            tags: tags(&list.provider, ids),
        };
        match denkeeper_db::import_lists::insert_import_list(pool, &definition).await {
            Ok(_) => log.done(format!("Import list {} added", list.provider.name)),
            Err(error) => log.failed(format!("import list {}: {error}", list.provider.name)),
        }
    }
}

/// A profile limited to indexers that didn't come keeps the ones that did;
/// with none of them left it comes disabled, rather than applying to every
/// indexer.
async fn apply_release_profiles(
    pool: &PgPool,
    data: &SonarrData,
    plan: &ImportPlan,
    ids: &IdMap,
    indexer_ids: &HashMap<i32, i32>,
    log: &mut ImportLog,
) {
    for (profile, item) in data.release_profiles.iter().zip(&plan.release_profiles) {
        if item.action != Action::Create {
            continue;
        }
        let ours = release_profile(profile, ids, indexer_ids);
        if profile.enabled && !ours.enabled {
            log.done(format!(
                "Release profile {}: none of its indexers came; added disabled",
                item.name
            ));
        }
        match denkeeper_db::profiles::insert_release_profile(pool, &ours).await {
            Ok(_) => log.done(format!("Release profile {} added", item.name)),
            Err(error) => log.failed(format!("release profile {}: {error}", item.name)),
        }
    }
}

fn release_profile(
    profile: &SonarrReleaseProfile,
    ids: &IdMap,
    indexer_ids: &HashMap<i32, i32>,
) -> denkeeper_profiles::release_profile::ReleaseProfile {
    let map = |sonarr: &[i32], to: &HashMap<i32, i32>| {
        let mut ours: Vec<i32> = sonarr.iter().filter_map(|id| to.get(id).copied()).collect();
        ours.sort_unstable();
        ours.dedup();
        ours
    };
    let indexers = map(&profile.indexer_ids, indexer_ids);
    let tags = map(&profile.tags, &ids.tags);
    let excluded_tags: Vec<i32> = map(&profile.excluded_tags, &ids.tags)
        .into_iter()
        .filter(|tag| !tags.contains(tag))
        .collect();
    denkeeper_profiles::release_profile::ReleaseProfile {
        id: 0,
        name: profile.name.clone(),
        enabled: profile.enabled && (profile.indexer_ids.is_empty() || !indexers.is_empty()),
        required: profile.required.clone(),
        ignored: profile.ignored.clone(),
        air_date_restriction: profile.air_date_restriction,
        air_date_grace_period: profile.air_date_grace_period,
        allow_season_pack_without_all_episodes_aired: profile
            .allow_season_pack_without_all_episodes_aired,
        // Disabled, it keeps Sonarr's ids out: they mean nothing here.
        indexer_ids: indexers,
        tags,
        excluded_tags,
    }
}

/// Connections come over without the test message a save through the API
/// sends: the import mustn't post to the owner's channels.
async fn apply_connections(
    pool: &PgPool,
    data: &SonarrData,
    plan: &ImportPlan,
    ids: &IdMap,
    log: &mut ImportLog,
) {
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
            &implementation.fields(denkeeper_profiles::Library::Series),
            |settings| implementation.validate(denkeeper_profiles::Library::Series, settings),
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
                denkeeper_notifications::Event::ALL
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
        match connections::insert_connection(
            pool,
            denkeeper_profiles::Library::Series,
            &definition,
            None,
        )
        .await
        {
            Ok(_) => log.done(format!("Connection {} added", connection.name)),
            Err(error) => log.failed(format!("connection {}: {error}", connection.name)),
        }
    }
}

fn tags(provider: &SonarrProvider, ids: &IdMap) -> Vec<i32> {
    let mut tags: Vec<i32> = provider
        .tags
        .iter()
        .filter_map(|tag| ids.tags.get(tag).copied())
        .collect();
    tags.sort_unstable();
    tags.dedup();
    tags
}

/// Sonarr's settings as the API would store them, or the first problem.
pub(crate) fn settings(
    provider: &SonarrProvider,
    fields: &[FieldDefinition],
    validate: impl Fn(&Map<String, Value>) -> Vec<SettingsFailure>,
) -> Result<Map<String, Value>, String> {
    let incoming = field_values(&provider.settings, fields);
    let settings = read_fields(fields, &incoming, None).map_err(first_failure)?;
    let failures = validate(&settings);
    if failures.is_empty() {
        Ok(settings)
    } else {
        Err(first_failure(failures))
    }
}

/// The values for `fields` from Sonarr's flattened settings: an enum name
/// (`"last"`, any letter case) becomes the option's value; a field Sonarr
/// doesn't have is left out (its default applies).
fn field_values(settings: &Map<String, Value>, fields: &[FieldDefinition]) -> Vec<(String, Value)> {
    fields
        .iter()
        .filter_map(|field| {
            let value = settings.get(field.name)?;
            let value = match value {
                Value::String(name) if !field.select_options.is_empty() => field
                    .select_options
                    .iter()
                    .find(|option| same_name(&option.name, name))
                    .map_or_else(|| value.clone(), |option| Value::from(option.value)),
                other => other.clone(),
            };
            Some((field.name.to_owned(), value))
        })
        .collect()
}

/// Option names compared as upstream's enum converter does: letter case and
/// spaces aside (`"Last"`, `"last"`; `"Keep Seeding"`, `"keepSeeding"`).
fn same_name(option: &str, stored: &str) -> bool {
    let plain = |text: &str| {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    plain(option) == plain(stored)
}

fn first_failure(failures: Vec<SettingsFailure>) -> String {
    failures
        .into_iter()
        .next()
        .map(|failure| {
            if failure.property_name.is_empty() {
                failure.message
            } else {
                format!("{}: {}", failure.property_name, failure.message)
            }
        })
        .unwrap_or_else(|| "its settings aren't valid".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn enum_names_become_option_values() {
        let fields = denkeeper_download::find_implementation("Transmission")
            .unwrap()
            .fields(denkeeper_profiles::Library::Series);
        let Value::Object(settings) = json!({
            "host": "localhost", "port": 9091, "recentTvPriority": "last",
            "olderTvPriority": "First", "notAField": 1
        }) else {
            unreachable!()
        };
        let values: HashMap<String, Value> = field_values(&settings, &fields).into_iter().collect();
        assert_eq!(values["recentTvPriority"], 0);
        assert_eq!(values["olderTvPriority"], 1);
        assert_eq!(values["host"], "localhost");
        assert!(!values.contains_key("notAField"));
    }

    #[test]
    fn names_compare_without_case_or_spaces() {
        assert!(same_name("Keep Seeding", "keepSeeding"));
        assert!(same_name("Last", "last"));
        assert!(!same_name("Last", "first"));
    }
}
