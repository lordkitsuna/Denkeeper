//! Applying the plan's providers (D177, 19l3), as the Radarr import's
//! (D176): the music's download clients, then indexers (which may name a
//! client), connections and remote path mappings; then import lists,
//! metadata consumers and auto tagging rules. Lidarr's settings are read
//! and validated with the music's field lists and validators; a copy
//! joins another library's copy of the same provider as one added
//! through Lidarr's API does. Connections come without a test message.
//! Keys and passwords come as they are, never logged.

use std::collections::HashMap;

use denkeeper_db::music::{self, MusicImportListDefinition};
use denkeeper_db::sqlx::PgPool;
use denkeeper_notifications::Event;
use denkeeper_profiles::Library;

use super::lidarr_model::LidarrData;
use super::lidarr_plan::LidarrPlan;
use super::lidarr_run::LidarrIds;
use crate::upstream_import::import_error::ImportError;
use crate::upstream_import::import_log::ImportLog;
use crate::upstream_import::plan_item::Action;
use crate::upstream_import::provider_settings::settings;
use crate::upstream_import::shared_apply::{self, ConditionIds};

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
    let clients = shared_apply::apply_download_clients(
        pool,
        Library::Music,
        &data.download_clients,
        &plan.download_clients,
        &ids.tags,
        log,
    )
    .await?;
    let indexer_ids = shared_apply::apply_indexers(
        pool,
        Library::Music,
        &data.indexers,
        &plan.indexers,
        &clients,
        &ids.tags,
        log,
    )
    .await?;
    shared_apply::apply_connections(
        pool,
        Library::Music,
        &Event::MUSIC,
        &data.connections,
        &plan.connections,
        &ids.tags,
        log,
    )
    .await?;
    shared_apply::apply_remote_path_mappings(
        pool,
        &data.remote_path_mappings,
        &plan.remote_path_mappings,
        log,
    )
    .await;
    Ok(indexer_ids)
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
            tags: shared_apply::mapped_ids(&list.provider.tags, &ids.tags),
        };
        match music::insert_music_import_list(pool, &definition).await {
            Ok(_) => log.done(format!("Import list {name} added")),
            Err(error) => log.failed(format!("import list {name}: {error}")),
        }
    }

    let kinds = crate::api::metadata_provider::music_implementations();
    shared_apply::apply_metadata_consumers(
        pool,
        Library::Music,
        &kinds,
        "Lidarr's settings applied",
        &data.metadata,
        &plan.metadata,
        log,
    )
    .await?;

    let condition_ids = [
        ConditionIds {
            specification: "TagSpecification",
            ids: &ids.tags,
            what: "tag",
        },
        ConditionIds {
            specification: "QualityProfileSpecification",
            ids: &ids.quality_profiles,
            what: "quality profile",
        },
        ConditionIds {
            specification: "MetadataProfileSpecification",
            ids: &ids.metadata_profiles,
            what: "metadata profile",
        },
    ];
    shared_apply::apply_auto_tags(
        pool,
        Library::Music,
        &data.auto_tags,
        &plan.auto_tags,
        &ids.tags,
        &condition_ids,
        log,
    )
    .await;
    Ok(())
}
