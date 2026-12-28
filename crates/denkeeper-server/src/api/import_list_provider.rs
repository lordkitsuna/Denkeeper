//! [`ImportLists`]: `/api/v5/importlist` as a provider kind (upstream's
//! `Sonarr.Api.V5/ImportLists`: `ImportListController`,
//! `ImportListResource`; D45).

use denkeeper_api::{parse_monitor, parse_new_item_monitor, parse_series_type};
use denkeeper_db::SaveProviderError;
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Priority, Trigger};
use denkeeper_db::import_lists::{self, ImportListDefinition};
use denkeeper_db::library;
use denkeeper_db::profiles;
use denkeeper_db::sqlx::{PgConnection, PgPool};
use denkeeper_importlists::{ImportList, find_implementation, implementations};
use denkeeper_parser::language::Language;
use denkeeper_provider::SettingsFailure;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::provider_routes::{Definition, ProviderImplementation, ProviderKind};
use crate::api::series_add::Failures;
use crate::disk;
use crate::import_lists::library_clean;

pub(crate) struct ImportLists;

/// `ImportListResource`'s own properties, enums as the API names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportListOptions {
    pub enable_automatic_add: bool,
    pub search_for_missing_episodes: bool,
    pub should_monitor: String,
    pub monitor_new_items: String,
    pub root_folder_path: Option<String>,
    pub quality_profile_id: i32,
    pub series_type: String,
    pub season_folder: bool,
    pub tag_existing: String,
    pub language_id: i32,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportListBody {
    enable_automatic_add: bool,
    search_for_missing_episodes: bool,
    should_monitor: Option<String>,
    monitor_new_items: Option<String>,
    root_folder_path: Option<String>,
    quality_profile_id: i32,
    series_type: Option<String>,
    season_folder: bool,
    tag_existing: Option<String>,
    language: Option<LanguageBody>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LanguageBody {
    id: i32,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportListBulk {
    enable_automatic_add: Option<bool>,
    root_folder_path: Option<String>,
    quality_profile_id: Option<i32>,
    language: Option<LanguageBody>,
    tag_existing: Option<String>,
}

fn invalid(message: &str) -> ApiError {
    ApiError::BadRequest(format!("Invalid import list: {message}"))
}

/// Upstream's `TagExistingType`, as the API names it.
fn parse_tag_existing(text: &str) -> Option<&'static str> {
    match text.trim().to_ascii_lowercase().as_str() {
        "none" => Some("none"),
        "add" => Some("add"),
        "sync" => Some("sync"),
        _ => None,
    }
}

/// A `TimeSpan` as .NET writes it (`06:00:00`).
pub(crate) fn time_span(minutes: i64) -> String {
    format!("{:02}:{:02}:00", minutes / 60, minutes % 60)
}

fn to_definition(row: ImportListDefinition) -> Definition<ImportListOptions> {
    Definition {
        name: row.name,
        implementation: row.implementation,
        config_contract: row.config_contract,
        settings: row.settings,
        tags: row.tags,
        options: ImportListOptions {
            enable_automatic_add: row.enable_automatic_add,
            search_for_missing_episodes: row.search_for_missing_episodes,
            should_monitor: row.should_monitor,
            monitor_new_items: row.monitor_new_items,
            root_folder_path: Some(row.root_folder_path),
            quality_profile_id: row.quality_profile_id,
            series_type: row.series_type,
            season_folder: row.season_folder,
            tag_existing: row.tag_existing,
            language_id: row.language_id,
        },
    }
}

fn to_row(definition: &Definition<ImportListOptions>) -> ImportListDefinition {
    let options = &definition.options;
    ImportListDefinition {
        name: definition.name.clone(),
        implementation: definition.implementation.clone(),
        config_contract: definition.config_contract.clone(),
        settings: definition.settings.clone(),
        enable_automatic_add: options.enable_automatic_add,
        search_for_missing_episodes: options.search_for_missing_episodes,
        should_monitor: options.should_monitor.clone(),
        monitor_new_items: options.monitor_new_items.clone(),
        quality_profile_id: options.quality_profile_id,
        series_type: options.series_type.clone(),
        season_folder: options.season_folder,
        root_folder_path: options.root_folder_path.clone().unwrap_or_default(),
        tag_existing: options.tag_existing.clone(),
        language_id: options.language_id,
        tags: definition.tags.clone(),
    }
}

/// The API's name for a monitor type, from what was sent.
fn monitor_name(text: &str) -> Option<String> {
    parse_monitor(text)?;
    let lower = text.trim().to_ascii_lowercase();
    [
        "unknown",
        "all",
        "future",
        "missing",
        "existing",
        "firstSeason",
        "lastSeason",
        "latestSeason",
        "pilot",
        "recent",
        "monitorSpecials",
        "unmonitorSpecials",
        "none",
        "skip",
    ]
    .into_iter()
    .find(|name| name.to_ascii_lowercase() == lower)
    .map(str::to_owned)
}

impl ProviderKind for ImportLists {
    type Options = ImportListOptions;

    const PATH: &'static str = "importlist";
    const NOUN: &'static str = "import list";

    fn implementations() -> Vec<ProviderImplementation> {
        implementations()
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

    /// C#'s defaults, as upstream's templates carry them.
    fn default_options(_implementation: &ProviderImplementation) -> ImportListOptions {
        ImportListOptions {
            enable_automatic_add: false,
            search_for_missing_episodes: false,
            should_monitor: "unknown".to_owned(),
            monitor_new_items: "all".to_owned(),
            root_folder_path: None,
            quality_profile_id: 0,
            series_type: "standard".to_owned(),
            season_folder: false,
            tag_existing: "none".to_owned(),
            language_id: Language::ENGLISH.id,
        }
    }

    fn options_from_body(
        body: &Value,
        _implementation: &ProviderImplementation,
    ) -> Result<ImportListOptions, ApiError> {
        let body: ImportListBody = denkeeper_api::case_insensitive::from_value(body.clone())
            .map_err(|error| invalid(&error.to_string()))?;
        let should_monitor = match body.should_monitor.as_deref() {
            None => "unknown".to_owned(),
            Some(text) => {
                monitor_name(text).ok_or_else(|| invalid(&format!("shouldMonitor {text}")))?
            }
        };
        let monitor_new_items = match body.monitor_new_items.as_deref() {
            None => "all",
            Some(text) => parse_new_item_monitor(text)
                .ok_or_else(|| invalid(&format!("monitorNewItems {text}")))?,
        };
        let series_type = match body.series_type.as_deref() {
            None => "standard".to_owned(),
            Some(text) => {
                parse_series_type(text).ok_or_else(|| invalid(&format!("seriesType {text}")))?;
                text.trim().to_ascii_lowercase()
            }
        };
        let tag_existing = match body.tag_existing.as_deref() {
            None => "none",
            Some(text) => {
                parse_tag_existing(text).ok_or_else(|| invalid(&format!("tagExisting {text}")))?
            }
        };
        Ok(ImportListOptions {
            enable_automatic_add: body.enable_automatic_add,
            search_for_missing_episodes: body.search_for_missing_episodes,
            should_monitor,
            monitor_new_items: monitor_new_items.to_owned(),
            root_folder_path: body.root_folder_path,
            quality_profile_id: body.quality_profile_id,
            series_type,
            season_folder: body.season_folder,
            tag_existing: tag_existing.to_owned(),
            // Upstream: English when none is sent.
            language_id: body
                .language
                .map_or(Language::ENGLISH.id, |language| language.id),
        })
    }

    /// Upstream's validators: the root folder a valid path and a root folder
    /// here, the quality profile one that exists, a known language.
    async fn validate_options(
        api: &ApiState,
        options: &ImportListOptions,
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
            if !library::root_folders(&api.pool)
                .await?
                .iter()
                .any(|folder| folder.path == clean)
            {
                failures.add(
                    "RootFolderPath",
                    "RootFolderExistsValidator",
                    format!("Root folder '{raw}' does not exist"),
                    json!(raw),
                );
            }
        }
        if options.quality_profile_id <= 0 {
            failures.add(
                "QualityProfileId",
                "GreaterThanValidator",
                "'Quality Profile Id' must be greater than '0'.".to_owned(),
                json!(options.quality_profile_id),
            );
        } else if !profiles::quality_profile_exists(&api.pool, options.quality_profile_id).await? {
            failures.add(
                "QualityProfileId",
                "QualityProfileExistsValidator",
                "Quality Profile does not exist".to_owned(),
                json!(options.quality_profile_id),
            );
        }
        if Language::by_id(options.language_id).is_none() {
            failures.add(
                "Language",
                "PredicateValidator",
                "Invalid Language value".to_owned(),
                json!({"id": options.language_id}),
            );
        }
        Ok(())
    }

    fn options_json(
        options: &ImportListOptions,
        implementation: Option<&ProviderImplementation>,
    ) -> Map<String, Value> {
        let found = implementation.and_then(|i| find_implementation(i.implementation));
        let list_type = found.map_or(denkeeper_importlists::ListType::Other, |i| i.list_type);
        let language = Language::by_id(options.language_id).unwrap_or(Language::ENGLISH);
        let value = json!({
            "enableAutomaticAdd": options.enable_automatic_add,
            "searchForMissingEpisodes": options.search_for_missing_episodes,
            "shouldMonitor": options.should_monitor,
            "monitorNewItems": options.monitor_new_items,
            "rootFolderPath": options.root_folder_path,
            "qualityProfileId": options.quality_profile_id,
            "seriesType": options.series_type,
            "language": {"id": language.id, "name": language.name},
            "seasonFolder": options.season_folder,
            "listType": list_type.as_str(),
            "listOrder": list_type.order(),
            "minRefreshInterval": time_span(found.map_or(6 * 60, |i| i.min_refresh_minutes)),
            "tagExisting": options.tag_existing,
        });
        match value {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    /// Upstream: a list is enabled by its automatic add.
    fn is_enabled(options: &ImportListOptions) -> bool {
        options.enable_automatic_add
    }

    /// Upstream's `ImportListBulkResourceMapper`: each property sent
    /// replaces the list's own; no validation, as upstream.
    fn apply_bulk(options: &mut ImportListOptions, body: &Value) -> Result<(), ApiError> {
        let bulk: ImportListBulk = denkeeper_api::case_insensitive::from_value(body.clone())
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
        if let Some(language) = bulk.language {
            options.language_id = language.id;
        }
        if let Some(text) = bulk.tag_existing.as_deref() {
            let tag_existing =
                parse_tag_existing(text).ok_or_else(|| invalid(&format!("tagExisting {text}")))?;
            options.tag_existing = tag_existing.to_owned();
        }
        Ok(())
    }

    async fn list(pool: &PgPool) -> Result<Vec<(i32, Definition<ImportListOptions>)>, ApiError> {
        Ok(import_lists::import_lists(pool)
            .await?
            .into_iter()
            .map(|row| (row.id, to_definition(row.definition)))
            .collect())
    }

    async fn get(
        pool: &PgPool,
        id: i32,
    ) -> Result<Option<Definition<ImportListOptions>>, ApiError> {
        Ok(import_lists::import_list(pool, id)
            .await?
            .map(|row| to_definition(row.definition)))
    }

    async fn insert(
        pool: &PgPool,
        definition: &Definition<ImportListOptions>,
    ) -> Result<i32, SaveProviderError> {
        import_lists::insert_import_list(pool, &to_row(definition)).await
    }

    async fn update(
        connection: &mut PgConnection,
        id: i32,
        definition: &Definition<ImportListOptions>,
    ) -> Result<bool, SaveProviderError> {
        import_lists::update_import_list(connection, id, &to_row(definition)).await
    }

    async fn delete(pool: &PgPool, ids: &[i32]) -> Result<(), ApiError> {
        import_lists::delete_import_lists(pool, ids).await?;
        // Upstream's `ProviderDeletedEvent` handler: the lists left may
        // now all have synced, so the clean library may be due (D47).
        let lists = import_lists::import_lists(pool).await?;
        library_clean::try_clean_library(pool, &lists).await?;
        Ok(())
    }

    /// Upstream's `ImportListUpdatedHandler`: a changed list syncs now.
    /// Upstream doesn't sync a new list until the schedule comes round; a
    /// new list syncs now here too (D47).
    async fn saved(api: &ApiState, id: i32) -> Result<(), ApiError> {
        let mut command = api
            .registry
            .new_command(
                command_names::IMPORT_LIST_SYNC,
                json!({"definitionId": id}),
                Priority::Normal,
                Trigger::Unspecified,
            )
            .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
        command.send_updates_to_client = true;
        // Upstream's `UpdateScheduledTask => !DefinitionId.HasValue`.
        command.update_scheduled_task = false;
        commands::push(&api.pool, &command).await?;
        Ok(())
    }

    async fn test(
        _api: &ApiState,
        definition: &Definition<ImportListOptions>,
    ) -> Vec<SettingsFailure> {
        match ImportList::new(&definition.implementation, &definition.settings) {
            Ok(list) => list.test().await,
            Err(error) => vec![SettingsFailure::new(
                "",
                format!("Test was aborted due to an error: {error}"),
                Value::Null,
                "",
            )],
        }
    }

    async fn action(name: &str, definition: &Definition<ImportListOptions>) -> Value {
        match ImportList::new(&definition.implementation, &definition.settings) {
            Ok(list) => list.action(name).await,
            Err(_) => Value::Null,
        }
    }
}
