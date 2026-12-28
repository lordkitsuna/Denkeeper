//! [`MusicImportLists`]: Lidarr's `/api/v1/importlist` as a provider
//! kind (upstream Lidarr's `Lidarr.Api.V1/ImportLists`:
//! `ImportListController`, `ImportListResource`, `ImportListBulkResource`;
//! D177).

use denkeeper_db::SaveProviderError;
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Priority, Trigger};
use denkeeper_db::music::{self, MusicImportListDefinition};
use denkeeper_db::sqlx::{PgConnection, PgPool};
use denkeeper_importlists::{
    ListType, MusicImportList, find_music_implementation, music_implementations,
};
use denkeeper_provider::SettingsFailure;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::import_list_provider::time_span;
use crate::api::provider_routes::{Definition, ProviderApi, ProviderImplementation, ProviderKind};
use crate::api::series_add::Failures;
use crate::disk;
use crate::music_import_lists::test_series;

pub(crate) struct MusicImportLists;

/// `ImportListResource`'s own properties, enums as the API names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MusicImportListOptions {
    pub enable_automatic_add: bool,
    pub should_monitor: String,
    pub should_monitor_existing: bool,
    pub should_search: bool,
    pub root_folder_path: Option<String>,
    pub monitor_new_items: String,
    pub quality_profile_id: i32,
    pub metadata_profile_id: i32,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MusicImportListBody {
    enable_automatic_add: bool,
    should_monitor: Option<String>,
    should_monitor_existing: bool,
    should_search: bool,
    root_folder_path: Option<String>,
    monitor_new_items: Option<String>,
    quality_profile_id: i32,
    metadata_profile_id: i32,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MusicImportListBulk {
    enable_automatic_add: Option<bool>,
    root_folder_path: Option<String>,
    quality_profile_id: Option<i32>,
}

fn invalid(message: &str) -> ApiError {
    ApiError::BadRequest(format!("Invalid import list: {message}"))
}

/// One of an enum's API names, any letter case.
fn named(names: &[&'static str], text: &str) -> Option<&'static str> {
    names
        .iter()
        .copied()
        .find(|name| name.eq_ignore_ascii_case(text.trim()))
}

/// Lidarr's `ImportListMonitorType`.
const SHOULD_MONITOR: [&str; 3] = ["none", "specificAlbum", "entireArtist"];
/// Lidarr's `NewItemMonitorTypes`.
const MONITOR_NEW_ITEMS: [&str; 3] = ["all", "none", "new"];

fn to_definition(row: MusicImportListDefinition) -> Definition<MusicImportListOptions> {
    Definition {
        name: row.name,
        implementation: row.implementation,
        config_contract: row.config_contract,
        settings: row.settings,
        tags: row.tags,
        options: MusicImportListOptions {
            enable_automatic_add: row.enable_automatic_add,
            should_monitor: row.should_monitor,
            should_monitor_existing: row.should_monitor_existing,
            should_search: row.should_search,
            root_folder_path: Some(row.root_folder_path),
            monitor_new_items: row.monitor_new_items,
            quality_profile_id: row.quality_profile_id,
            metadata_profile_id: row.metadata_profile_id,
        },
    }
}

fn to_row(definition: &Definition<MusicImportListOptions>) -> MusicImportListDefinition {
    let options = &definition.options;
    MusicImportListDefinition {
        name: definition.name.clone(),
        implementation: definition.implementation.clone(),
        config_contract: definition.config_contract.clone(),
        settings: definition.settings.clone(),
        enable_automatic_add: options.enable_automatic_add,
        should_monitor: options.should_monitor.clone(),
        should_monitor_existing: options.should_monitor_existing,
        should_search: options.should_search,
        root_folder_path: options.root_folder_path.clone().unwrap_or_default(),
        monitor_new_items: options.monitor_new_items.clone(),
        quality_profile_id: options.quality_profile_id,
        metadata_profile_id: options.metadata_profile_id,
        tags: definition.tags.clone(),
    }
}

impl ProviderKind for MusicImportLists {
    type Options = MusicImportListOptions;

    const PATH: &'static str = "importlist";
    const NOUN: &'static str = "import list";
    const API: ProviderApi = ProviderApi::V1;

    fn implementations() -> Vec<ProviderImplementation> {
        music_implementations()
            .iter()
            .map(|implementation| ProviderImplementation {
                implementation: implementation.implementation,
                implementation_name: implementation.implementation_name,
                config_contract: implementation.config_contract,
                protocol: "",
                fields: implementation.fields(),
                info_link: implementation.info_link(),
                presets: Vec::new(),
                validate: Box::new(|settings| implementation.validate(settings)),
            })
            .collect()
    }

    /// Lidarr's `ImportListBase.DefaultDefinitions`: automatic add on
    /// when the default settings are valid; the definition's own
    /// defaults (`None`, monitoring `all`).
    fn default_options(implementation: &ProviderImplementation) -> MusicImportListOptions {
        let defaults: Map<String, Value> = implementation
            .fields
            .iter()
            .map(|field| (field.name.to_owned(), field.default.clone()))
            .collect();
        MusicImportListOptions {
            enable_automatic_add: (implementation.validate)(&defaults).is_empty(),
            should_monitor: "none".to_owned(),
            should_monitor_existing: false,
            should_search: false,
            root_folder_path: None,
            monitor_new_items: "all".to_owned(),
            quality_profile_id: 0,
            metadata_profile_id: 0,
        }
    }

    fn options_from_body(
        body: &Value,
        _implementation: &ProviderImplementation,
    ) -> Result<MusicImportListOptions, ApiError> {
        let body: MusicImportListBody = denkeeper_api::case_insensitive::from_value(body.clone())
            .map_err(|error| invalid(&error.to_string()))?;
        let should_monitor = match body.should_monitor.as_deref() {
            None => "none",
            Some(text) => named(&SHOULD_MONITOR, text)
                .ok_or_else(|| invalid(&format!("shouldMonitor {text}")))?,
        };
        let monitor_new_items = match body.monitor_new_items.as_deref() {
            None => "all",
            Some(text) => named(&MONITOR_NEW_ITEMS, text)
                .ok_or_else(|| invalid(&format!("monitorNewItems {text}")))?,
        };
        Ok(MusicImportListOptions {
            enable_automatic_add: body.enable_automatic_add,
            should_monitor: should_monitor.to_owned(),
            should_monitor_existing: body.should_monitor_existing,
            should_search: body.should_search,
            root_folder_path: body.root_folder_path,
            monitor_new_items: monitor_new_items.to_owned(),
            quality_profile_id: body.quality_profile_id,
            metadata_profile_id: body.metadata_profile_id,
        })
    }

    /// Lidarr's controller rules: the root folder a valid path and a
    /// music root folder, each profile a valid id of one that exists.
    async fn validate_options(
        api: &ApiState,
        options: &MusicImportListOptions,
        failures: &mut Failures,
    ) -> Result<(), ApiError> {
        let raw = options.root_folder_path.clone().unwrap_or_default();
        if !disk::is_valid_path(&raw) {
            failures.add(
                "RootFolderPath",
                "PathValidator",
                format!("Invalid Path: '{raw}'"),
                json!(options.root_folder_path),
            );
        } else {
            let clean = disk::clean_path(&raw);
            if !music::music_root_folders(&api.pool)
                .await?
                .iter()
                .any(|folder| disk::clean_path(&folder.path) == clean)
            {
                failures.add(
                    "RootFolderPath",
                    "RootFolderExistsValidator",
                    format!("Root folder '{raw}' does not exist"),
                    json!(raw),
                );
            }
        }
        let qualities = music::music_quality_profiles(&api.pool).await?;
        let metadatas = music::music_metadata_profiles(&api.pool).await?;
        let quality = options.quality_profile_id;
        let metadata = options.metadata_profile_id;
        for (field, display, value, known, code, message) in [
            (
                "QualityProfileId",
                "Quality Profile Id",
                quality,
                qualities.iter().any(|profile| profile.id == quality),
                "QualityProfileExistsValidator",
                "Quality Profile does not exist",
            ),
            (
                "MetadataProfileId",
                "Metadata Profile Id",
                metadata,
                metadatas.iter().any(|profile| profile.id == metadata),
                "MetadataProfileExistsValidator",
                "Metadata profile does not exist",
            ),
        ] {
            if value <= 0 {
                failures.add(
                    field,
                    "GreaterThanValidator",
                    format!("'{display}' must be greater than '0'."),
                    json!(value),
                );
            } else if !known {
                failures.add(field, code, message.to_owned(), json!(value));
            }
        }
        Ok(())
    }

    fn options_json(
        options: &MusicImportListOptions,
        implementation: Option<&ProviderImplementation>,
    ) -> Map<String, Value> {
        let found = implementation.and_then(|i| find_music_implementation(i.implementation));
        let list_type = found.map_or(ListType::Other, |i| i.list_type);
        let value = json!({
            "enableAutomaticAdd": options.enable_automatic_add,
            "shouldMonitor": options.should_monitor,
            "shouldMonitorExisting": options.should_monitor_existing,
            "shouldSearch": options.should_search,
            "rootFolderPath": options.root_folder_path,
            "monitorNewItems": options.monitor_new_items,
            "qualityProfileId": options.quality_profile_id,
            "metadataProfileId": options.metadata_profile_id,
            "listType": list_type.as_str(),
            "listOrder": list_type.music_order(),
            "minRefreshInterval": time_span(found.map_or(0, |i| i.min_refresh_minutes)),
        });
        match value {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    /// Lidarr's `ImportListDefinition.Enable => EnableAutomaticAdd`.
    fn is_enabled(options: &MusicImportListOptions) -> bool {
        options.enable_automatic_add
    }

    fn apply_bulk(options: &mut MusicImportListOptions, body: &Value) -> Result<(), ApiError> {
        let bulk: MusicImportListBulk = denkeeper_api::case_insensitive::from_value(body.clone())
            .map_err(|error| invalid(&error.to_string()))?;
        options.enable_automatic_add = bulk
            .enable_automatic_add
            .unwrap_or(options.enable_automatic_add);
        if let Some(path) = bulk.root_folder_path {
            options.root_folder_path = Some(path);
        }
        options.quality_profile_id = bulk
            .quality_profile_id
            .unwrap_or(options.quality_profile_id);
        Ok(())
    }

    async fn list(
        pool: &PgPool,
    ) -> Result<Vec<(i32, Definition<MusicImportListOptions>)>, ApiError> {
        Ok(music::music_import_lists(pool)
            .await?
            .into_iter()
            .map(|row| (row.id, to_definition(row.definition)))
            .collect())
    }

    async fn get(
        pool: &PgPool,
        id: i32,
    ) -> Result<Option<Definition<MusicImportListOptions>>, ApiError> {
        Ok(music::music_import_list(pool, id)
            .await?
            .map(|row| to_definition(row.definition)))
    }

    async fn insert(
        pool: &PgPool,
        definition: &Definition<MusicImportListOptions>,
    ) -> Result<i32, SaveProviderError> {
        music::insert_music_import_list(pool, &to_row(definition)).await
    }

    async fn update(
        connection: &mut PgConnection,
        id: i32,
        definition: &Definition<MusicImportListOptions>,
    ) -> Result<bool, SaveProviderError> {
        music::update_music_import_list(connection, id, &to_row(definition)).await
    }

    async fn delete(pool: &PgPool, ids: &[i32]) -> Result<(), ApiError> {
        music::delete_music_import_lists(pool, ids).await?;
        Ok(())
    }

    /// Lidarr's `ImportListUpdatedHandler`: a list added or changed
    /// syncs now, named by `musicDefinitionId` since the command's name
    /// is shared with the shows' and the movies' (D177).
    async fn saved(api: &ApiState, id: i32) -> Result<(), ApiError> {
        let mut command = api
            .registry
            .new_command(
                command_names::IMPORT_LIST_SYNC,
                json!({"musicDefinitionId": id}),
                Priority::Normal,
                Trigger::Unspecified,
            )
            .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
        command.send_updates_to_client = true;
        command.update_scheduled_task = false;
        commands::push(&api.pool, &command).await?;
        Ok(())
    }

    async fn test(
        api: &ApiState,
        definition: &Definition<MusicImportListOptions>,
    ) -> Vec<SettingsFailure> {
        match MusicImportList::new(&definition.implementation, &definition.settings) {
            Ok(list) => match test_series(api.musicbrainz.as_deref(), &list).await {
                Some(failures) => failures,
                None => list.test().await,
            },
            Err(error) => vec![SettingsFailure::new(
                "",
                format!("Test was aborted due to an error: {error}"),
                Value::Null,
                "",
            )],
        }
    }

    async fn action(name: &str, definition: &Definition<MusicImportListOptions>) -> Value {
        match MusicImportList::new(&definition.implementation, &definition.settings) {
            Ok(list) => list.action(name).await,
            Err(_) => Value::Null,
        }
    }
}
