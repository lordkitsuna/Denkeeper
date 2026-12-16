//! [`DownloadClients`]: `/api/v5/downloadclient` as a provider kind
//! (upstream's `DownloadClientController` and `DownloadClientResource`).

use denkeeper_db::SaveProviderError;
use denkeeper_db::downloads::{self, DownloadClientDefinition};
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::{DownloadClient, implementations};
use denkeeper_provider::SettingsFailure;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::provider_routes::{Definition, ProviderImplementation, ProviderKind};
use crate::api::series_add::Failures;

pub(crate) struct DownloadClients;

/// `DownloadClientResource`'s own properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClientOptions {
    pub enable: bool,
    pub protocol: String,
    pub priority: i32,
    pub remove_completed_downloads: bool,
    pub remove_failed_downloads: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ClientBody {
    enable: bool,
    priority: i32,
    remove_completed_downloads: bool,
    remove_failed_downloads: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ClientBulk {
    enable: Option<bool>,
    priority: Option<i32>,
    remove_completed_downloads: Option<bool>,
    remove_failed_downloads: Option<bool>,
}

fn invalid(error: &serde_json::Error) -> ApiError {
    ApiError::BadRequest(format!("Invalid download client: {error}"))
}

fn to_definition(row: DownloadClientDefinition) -> Definition<ClientOptions> {
    Definition {
        name: row.name,
        implementation: row.implementation,
        config_contract: row.config_contract,
        settings: row.settings,
        tags: row.tags,
        options: ClientOptions {
            enable: row.enable,
            protocol: row.protocol,
            priority: row.priority,
            remove_completed_downloads: row.remove_completed_downloads,
            remove_failed_downloads: row.remove_failed_downloads,
        },
    }
}

fn to_row(definition: &Definition<ClientOptions>) -> DownloadClientDefinition {
    let options = &definition.options;
    DownloadClientDefinition {
        name: definition.name.clone(),
        implementation: definition.implementation.clone(),
        config_contract: definition.config_contract.clone(),
        settings: definition.settings.clone(),
        enable: options.enable,
        protocol: options.protocol.clone(),
        priority: options.priority,
        remove_completed_downloads: options.remove_completed_downloads,
        remove_failed_downloads: options.remove_failed_downloads,
        tags: definition.tags.clone(),
    }
}

impl ProviderKind for DownloadClients {
    type Options = ClientOptions;

    const PATH: &'static str = "downloadclient";
    const NOUN: &'static str = "download client";

    fn implementations() -> Vec<ProviderImplementation> {
        implementations()
            .iter()
            .map(|implementation| ProviderImplementation {
                implementation: implementation.implementation,
                implementation_name: implementation.implementation_name,
                config_contract: implementation.config_contract,
                protocol: implementation.protocol.as_str(),
                fields: implementation.fields(),
                info_link: implementation.info_link(),
                presets: Vec::new(),
                validate: Box::new(|settings| implementation.validate(settings)),
            })
            .collect()
    }

    /// Upstream's `DownloadClientDefinition` defaults; templates are not
    /// enabled.
    fn default_options(implementation: &ProviderImplementation) -> ClientOptions {
        ClientOptions {
            enable: false,
            protocol: implementation.protocol.to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
        }
    }

    fn options_from_body(
        body: &Value,
        implementation: &ProviderImplementation,
    ) -> Result<ClientOptions, ApiError> {
        let body: ClientBody = denkeeper_api::case_insensitive::from_value(body.clone())
            .map_err(|error| invalid(&error))?;
        Ok(ClientOptions {
            enable: body.enable,
            protocol: implementation.protocol.to_owned(),
            priority: body.priority,
            remove_completed_downloads: body.remove_completed_downloads,
            remove_failed_downloads: body.remove_failed_downloads,
        })
    }

    async fn validate_options(
        _api: &ApiState,
        options: &ClientOptions,
        failures: &mut Failures,
    ) -> Result<(), ApiError> {
        if !(1..=50).contains(&options.priority) {
            failures.add(
                "Priority",
                "InclusiveBetweenValidator",
                format!(
                    "'Priority' must be between 1 and 50. You entered {}.",
                    options.priority
                ),
                json!(options.priority),
            );
        }
        Ok(())
    }

    fn options_json(
        options: &ClientOptions,
        _implementation: Option<&ProviderImplementation>,
    ) -> Map<String, Value> {
        let value = json!({
            "enable": options.enable,
            "protocol": options.protocol,
            "priority": options.priority,
            "removeCompletedDownloads": options.remove_completed_downloads,
            "removeFailedDownloads": options.remove_failed_downloads,
        });
        match value {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    fn is_enabled(options: &ClientOptions) -> bool {
        options.enable
    }

    fn apply_bulk(options: &mut ClientOptions, body: &Value) -> Result<(), ApiError> {
        let bulk: ClientBulk = denkeeper_api::case_insensitive::from_value(body.clone())
            .map_err(|error| invalid(&error))?;
        options.enable = bulk.enable.unwrap_or(options.enable);
        options.priority = bulk.priority.unwrap_or(options.priority);
        options.remove_completed_downloads = bulk
            .remove_completed_downloads
            .unwrap_or(options.remove_completed_downloads);
        options.remove_failed_downloads = bulk
            .remove_failed_downloads
            .unwrap_or(options.remove_failed_downloads);
        Ok(())
    }

    async fn list(pool: &PgPool) -> Result<Vec<(i32, Definition<ClientOptions>)>, ApiError> {
        let rows = downloads::download_clients(pool).await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.id, to_definition(row.definition)))
            .collect())
    }

    async fn get(pool: &PgPool, id: i32) -> Result<Option<Definition<ClientOptions>>, ApiError> {
        Ok(downloads::download_client(pool, id)
            .await?
            .map(|row| to_definition(row.definition)))
    }

    async fn insert(
        pool: &PgPool,
        definition: &Definition<ClientOptions>,
    ) -> Result<i32, SaveProviderError> {
        downloads::insert_download_client(pool, &to_row(definition)).await
    }

    async fn update(
        pool: &PgPool,
        id: i32,
        definition: &Definition<ClientOptions>,
    ) -> Result<bool, SaveProviderError> {
        downloads::update_download_client(pool, id, &to_row(definition)).await
    }

    /// Their tracked downloads go with them.
    async fn delete(pool: &PgPool, ids: &[i32]) -> Result<(), ApiError> {
        downloads::delete_download_clients(pool, ids).await?;
        Ok(())
    }

    async fn test(definition: &Definition<ClientOptions>) -> Vec<SettingsFailure> {
        match DownloadClient::new(
            &definition.implementation,
            &definition.settings,
            definition.options.remove_completed_downloads,
        ) {
            Ok(client) => client.test().await,
            Err(error) => vec![SettingsFailure::new(
                "",
                format!("Unknown exception: {error}"),
                Value::Null,
                "PredicateValidator",
            )],
        }
    }

    /// Transmission has no actions.
    async fn action(_name: &str, _definition: &Definition<ClientOptions>) -> Value {
        Value::Null
    }
}
