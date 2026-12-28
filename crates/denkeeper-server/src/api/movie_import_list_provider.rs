//! [`MovieImportLists`]: Radarr's `/api/v3/importlist` as a provider kind
//! (upstream Radarr's `Radarr.Api.V3/ImportLists`: `ImportListController`,
//! `ImportListResource`, `ImportListBulkResource`; D160).

use denkeeper_api::parse_minimum_availability;
use denkeeper_db::SaveProviderError;
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Priority, Trigger};
use denkeeper_db::library;
use denkeeper_db::movies::{self, MovieImportListDefinition};
use denkeeper_db::sqlx::{PgConnection, PgPool};
use denkeeper_importlists::{
    ListType, MovieImportList, find_movie_implementation, movie_implementations,
};
use denkeeper_provider::SettingsFailure;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::import_list_provider::time_span;
use crate::api::movie_routes::profile_exists;
use crate::api::provider_routes::{Definition, ProviderApi, ProviderImplementation, ProviderKind};
use crate::api::series_add::Failures;
use crate::disk;

pub(crate) struct MovieImportLists;

/// `ImportListResource`'s own properties, enums as the API names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MovieImportListOptions {
    pub enabled: bool,
    pub enable_auto: bool,
    pub monitor: String,
    pub root_folder_path: Option<String>,
    pub quality_profile_id: i32,
    pub search_on_add: bool,
    pub minimum_availability: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MovieImportListBody {
    enabled: bool,
    enable_auto: bool,
    monitor: Option<String>,
    root_folder_path: Option<String>,
    quality_profile_id: i32,
    search_on_add: bool,
    minimum_availability: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MovieImportListBulk {
    enabled: Option<bool>,
    enable_auto: Option<bool>,
    root_folder_path: Option<String>,
    quality_profile_id: Option<i32>,
    minimum_availability: Option<String>,
}

fn invalid(message: &str) -> ApiError {
    ApiError::BadRequest(format!("Invalid import list: {message}"))
}

/// Radarr's `MonitorTypes`, as the API names them.
fn parse_monitor(text: &str) -> Option<&'static str> {
    ["movieOnly", "movieAndCollection", "none"]
        .into_iter()
        .find(|name| name.eq_ignore_ascii_case(text.trim()))
}

fn availability(text: &str) -> Result<&'static str, ApiError> {
    parse_minimum_availability(text.trim())
        .ok_or_else(|| invalid(&format!("minimumAvailability {text}")))
}

fn to_definition(row: MovieImportListDefinition) -> Definition<MovieImportListOptions> {
    Definition {
        name: row.name,
        implementation: row.implementation,
        config_contract: row.config_contract,
        settings: row.settings,
        tags: row.tags,
        options: MovieImportListOptions {
            enabled: row.enabled,
            enable_auto: row.enable_auto,
            monitor: row.monitor,
            root_folder_path: Some(row.root_folder_path),
            quality_profile_id: row.quality_profile_id,
            search_on_add: row.search_on_add,
            minimum_availability: row.minimum_availability,
        },
    }
}

fn to_row(definition: &Definition<MovieImportListOptions>) -> MovieImportListDefinition {
    let options = &definition.options;
    MovieImportListDefinition {
        name: definition.name.clone(),
        implementation: definition.implementation.clone(),
        config_contract: definition.config_contract.clone(),
        settings: definition.settings.clone(),
        enabled: options.enabled,
        enable_auto: options.enable_auto,
        monitor: options.monitor.clone(),
        quality_profile_id: options.quality_profile_id,
        root_folder_path: options.root_folder_path.clone().unwrap_or_default(),
        search_on_add: options.search_on_add,
        minimum_availability: options.minimum_availability.clone(),
        tags: definition.tags.clone(),
    }
}

/// The IMDb list presets of Radarr's `RSSImport.DefaultDefinitions`.
fn rss_presets() -> Vec<(&'static str, Map<String, Value>)> {
    let link = |url: &str| {
        let mut settings = Map::new();
        settings.insert("link".to_owned(), json!(url));
        settings
    };
    vec![
        ("IMDb List", link("https://rss.imdb.com/list/YOURLISTID")),
        (
            "IMDb Watchlist",
            link("https://rss.imdb.com/user/IMDBUSERID/watchlist"),
        ),
    ]
}

impl ProviderKind for MovieImportLists {
    type Options = MovieImportListOptions;

    const PATH: &'static str = "importlist";
    const NOUN: &'static str = "import list";
    const API: ProviderApi = ProviderApi::V3;

    fn implementations() -> Vec<ProviderImplementation> {
        movie_implementations()
            .iter()
            .map(|implementation| ProviderImplementation {
                implementation: implementation.implementation,
                implementation_name: implementation.implementation_name,
                config_contract: implementation.config_contract,
                protocol: "",
                fields: implementation.fields(),
                info_link: implementation.info_link(),
                presets: if implementation.implementation == "RSSImport" {
                    rss_presets()
                } else {
                    Vec::new()
                },
                validate: Box::new(|settings| implementation.validate(settings)),
            })
            .collect()
    }

    /// Radarr's `ImportListBase.DefaultDefinitions`: enabled when the
    /// default settings are valid, automatic add on.
    fn default_options(implementation: &ProviderImplementation) -> MovieImportListOptions {
        let defaults: Map<String, Value> = implementation
            .fields
            .iter()
            .map(|field| (field.name.to_owned(), field.default.clone()))
            .collect();
        MovieImportListOptions {
            enabled: (implementation.validate)(&defaults).is_empty(),
            enable_auto: true,
            monitor: "movieOnly".to_owned(),
            root_folder_path: None,
            quality_profile_id: 0,
            search_on_add: false,
            minimum_availability: "tba".to_owned(),
        }
    }

    fn options_from_body(
        body: &Value,
        _implementation: &ProviderImplementation,
    ) -> Result<MovieImportListOptions, ApiError> {
        let body: MovieImportListBody = denkeeper_api::case_insensitive::from_value(body.clone())
            .map_err(|error| invalid(&error.to_string()))?;
        let monitor = match body.monitor.as_deref() {
            None => "movieOnly",
            Some(text) => parse_monitor(text).ok_or_else(|| invalid(&format!("monitor {text}")))?,
        };
        let minimum_availability = match body.minimum_availability.as_deref() {
            None => "tba",
            Some(text) => availability(text)?,
        };
        Ok(MovieImportListOptions {
            enabled: body.enabled,
            enable_auto: body.enable_auto,
            monitor: monitor.to_owned(),
            root_folder_path: body.root_folder_path,
            quality_profile_id: body.quality_profile_id,
            search_on_add: body.search_on_add,
            minimum_availability: minimum_availability.to_owned(),
        })
    }

    /// Radarr's controller rules: the root folder a valid path and a movie
    /// root folder, the quality profile a valid id of one that exists.
    async fn validate_options(
        api: &ApiState,
        options: &MovieImportListOptions,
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
            if !library::movie_root_folders(&api.pool)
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
        } else if !profile_exists(api, options.quality_profile_id).await? {
            failures.add(
                "QualityProfileId",
                "QualityProfileExistsValidator",
                "Quality Profile does not exist".to_owned(),
                json!(options.quality_profile_id),
            );
        }
        Ok(())
    }

    fn options_json(
        options: &MovieImportListOptions,
        implementation: Option<&ProviderImplementation>,
    ) -> Map<String, Value> {
        let found = implementation.and_then(|i| find_movie_implementation(i.implementation));
        let list_type = found.map_or(ListType::Other, |i| i.list_type);
        let value = json!({
            "enabled": options.enabled,
            "enableAuto": options.enable_auto,
            "monitor": options.monitor,
            "rootFolderPath": options.root_folder_path,
            "qualityProfileId": options.quality_profile_id,
            "searchOnAdd": options.search_on_add,
            "minimumAvailability": options.minimum_availability,
            "listType": list_type.as_str(),
            "listOrder": list_type.movie_order(),
            "minRefreshInterval": time_span(found.map_or(0, |i| i.min_refresh_minutes)),
        });
        match value {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    /// Radarr's `ImportListDefinition.Enable => Enabled`.
    fn is_enabled(options: &MovieImportListOptions) -> bool {
        options.enabled
    }

    fn apply_bulk(options: &mut MovieImportListOptions, body: &Value) -> Result<(), ApiError> {
        let bulk: MovieImportListBulk = denkeeper_api::case_insensitive::from_value(body.clone())
            .map_err(|error| invalid(&error.to_string()))?;
        options.enabled = bulk.enabled.unwrap_or(options.enabled);
        options.enable_auto = bulk.enable_auto.unwrap_or(options.enable_auto);
        if let Some(path) = bulk.root_folder_path {
            options.root_folder_path = Some(path);
        }
        options.quality_profile_id = bulk
            .quality_profile_id
            .unwrap_or(options.quality_profile_id);
        if let Some(text) = bulk.minimum_availability.as_deref() {
            availability(text)?.clone_into(&mut options.minimum_availability);
        }
        Ok(())
    }

    async fn list(
        pool: &PgPool,
    ) -> Result<Vec<(i32, Definition<MovieImportListOptions>)>, ApiError> {
        Ok(movies::movie_import_lists(pool)
            .await?
            .into_iter()
            .map(|row| (row.id, to_definition(row.definition)))
            .collect())
    }

    async fn get(
        pool: &PgPool,
        id: i32,
    ) -> Result<Option<Definition<MovieImportListOptions>>, ApiError> {
        Ok(movies::movie_import_list(pool, id)
            .await?
            .map(|row| to_definition(row.definition)))
    }

    async fn insert(
        pool: &PgPool,
        definition: &Definition<MovieImportListOptions>,
    ) -> Result<i32, SaveProviderError> {
        movies::insert_movie_import_list(pool, &to_row(definition)).await
    }

    async fn update(
        connection: &mut PgConnection,
        id: i32,
        definition: &Definition<MovieImportListOptions>,
    ) -> Result<bool, SaveProviderError> {
        movies::update_movie_import_list(connection, id, &to_row(definition)).await
    }

    async fn delete(pool: &PgPool, ids: &[i32]) -> Result<(), ApiError> {
        movies::delete_movie_import_lists(pool, ids).await?;
        Ok(())
    }

    /// Radarr's `ImportListUpdatedHandler`: a list added or changed syncs
    /// now, named by `movieDefinitionId` since the command's name is
    /// shared with the shows' (D161).
    async fn saved(api: &ApiState, id: i32) -> Result<(), ApiError> {
        let mut command = api
            .registry
            .new_command(
                command_names::IMPORT_LIST_SYNC,
                json!({"movieDefinitionId": id}),
                Priority::Normal,
                Trigger::Unspecified,
            )
            .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
        command.send_updates_to_client = true;
        command.update_scheduled_task = false;
        commands::push(&api.pool, &command).await?;
        Ok(())
    }

    /// A TMDb list's test reads its first page through TMDB (D165).
    async fn test(
        api: &ApiState,
        definition: &Definition<MovieImportListOptions>,
    ) -> Vec<SettingsFailure> {
        match MovieImportList::new(&definition.implementation, &definition.settings) {
            Ok(list) => match list.tmdb_plan(chrono::Utc::now().date_naive()) {
                Some(plan) => {
                    crate::movie_import_lists::test_tmdb_list(api.tmdb.as_deref(), &plan).await
                }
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

    async fn action(name: &str, definition: &Definition<MovieImportListOptions>) -> Value {
        match MovieImportList::new(&definition.implementation, &definition.settings) {
            Ok(list) => list.action(name).await,
            Err(_) => Value::Null,
        }
    }
}
