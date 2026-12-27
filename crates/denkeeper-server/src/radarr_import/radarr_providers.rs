//! Applying the plan's providers (D176, 17j3a): the movies' download
//! clients, then indexers (which may name a client), connections and
//! remote path mappings. Radarr's settings are read and validated as the
//! Sonarr import reads Sonarr's (the movies' field lists and validators);
//! a copy joins the shows' copy of the same provider as one added through
//! Radarr's API does (D129–D131). Connections come without a test
//! message. Keys and passwords come as they are, never logged.

use std::collections::HashMap;

use denkeeper_db::movies::{self, MovieImportListDefinition};
use denkeeper_db::sqlx::PgPool;
use denkeeper_notifications::Event;
use denkeeper_profiles::Library;

use super::radarr_model::RadarrData;
use super::radarr_plan::RadarrPlan;
use super::radarr_run::RadarrIds;
use crate::upstream_import::import_error::ImportError;
use crate::upstream_import::import_log::ImportLog;
use crate::upstream_import::plan_item::Action;
use crate::upstream_import::provider_settings::settings;
use crate::upstream_import::shared_apply::{self, ConditionIds};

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
    let clients = shared_apply::apply_download_clients(
        pool,
        Library::Movies,
        &data.download_clients,
        &plan.download_clients,
        &ids.tags,
        log,
    )
    .await?;
    let indexer_ids = shared_apply::apply_indexers(
        pool,
        Library::Movies,
        &data.indexers,
        &plan.indexers,
        &clients,
        &ids.tags,
        log,
    )
    .await?;
    shared_apply::apply_connections(
        pool,
        Library::Movies,
        &Event::MOVIES,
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
            tags: shared_apply::mapped_ids(&list.provider.tags, &ids.tags),
        };
        match movies::insert_movie_import_list(pool, &definition).await {
            Ok(_) => log.done(format!("Import list {name} added")),
            Err(error) => log.failed(format!("import list {name}: {error}")),
        }
    }

    let kinds = crate::api::metadata_provider::movie_implementations();
    shared_apply::apply_metadata_consumers(
        pool,
        Library::Movies,
        &kinds,
        "Radarr's settings applied",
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
    ];
    shared_apply::apply_auto_tags(
        pool,
        Library::Movies,
        &data.auto_tags,
        &plan.auto_tags,
        &ids.tags,
        &condition_ids,
        log,
    )
    .await;
    Ok(())
}
