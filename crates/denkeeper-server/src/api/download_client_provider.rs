//! [`DownloadClients`]: `/api/v5/downloadclient` as a provider kind
//! (upstream's `DownloadClientController` and `DownloadClientResource`),
//! [`MovieDownloadClients`]: Radarr's `/api/v3/downloadclient` (D130),
//! and [`MusicDownloadClients`]: Lidarr's `/api/v1/downloadclient`
//! (D177). Each library has its own copy of a client; a copy saved
//! through any API brings its linked copies' shared fields along.

use denkeeper_db::SaveProviderError;
use denkeeper_db::downloads::{self, DownloadClientDefinition};
use denkeeper_db::sqlx::{PgConnection, PgPool};
use denkeeper_download::{
    DownloadClient, implementations, movie_failures, music_failures, series_settings,
};
use denkeeper_profiles::Library;
use denkeeper_provider::SettingsFailure;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::provider_routes::{
    Definition, LIB_MOVIES, LIB_MUSIC, LIB_SHOWS, ProviderApi, ProviderImplementation,
    ProviderKind, api_of, library_of,
};
use crate::api::series_add::Failures;

/// The download clients of one library (a `LIB_*` value).
pub(crate) struct ClientKind<const KIND: u8>;

/// The shows' clients, `/api/v5/downloadclient`.
pub(crate) type DownloadClients = ClientKind<LIB_SHOWS>;
/// The movies' clients, Radarr's `/api/v3/downloadclient`.
pub(crate) type MovieDownloadClients = ClientKind<LIB_MOVIES>;
/// The music's clients, Lidarr's `/api/v1/downloadclient`.
pub(crate) type MusicDownloadClients = ClientKind<LIB_MUSIC>;

/// The settings that say which client a definition talks to: a copy in
/// the other library with the same ones (and implementation and name) is
/// the same client.
const SAME_CLIENT: &[&str] = &[
    "host",
    "port",
    "urlBase",
    "torrentFolder",
    "nzbFolder",
    "watchFolder",
];

impl<const KIND: u8> ClientKind<KIND> {
    const LIBRARY: Library = library_of(KIND);

    /// Another library's copy to link a new one to, if one has the same
    /// implementation, name (ignoring case) and [`SAME_CLIENT`] settings and
    /// no copy here yet; the shows' first, then the movies', then the
    /// music's.
    pub(crate) async fn link_for(
        pool: &PgPool,
        definition: &DownloadClientDefinition,
    ) -> Result<Option<i32>, denkeeper_db::sqlx::Error> {
        let here: Vec<i32> = downloads::download_clients(pool, Self::LIBRARY)
            .await?
            .iter()
            .map(|row| row.link_id)
            .collect();
        let same = |row: &DownloadClientDefinition, key: &str| {
            row.settings.get(key).unwrap_or(&Value::Null)
                == definition.settings.get(key).unwrap_or(&Value::Null)
        };
        for other in [Library::Series, Library::Movies, Library::Music] {
            if other == Self::LIBRARY {
                continue;
            }
            let found = downloads::download_clients(pool, other)
                .await?
                .into_iter()
                .find(|row| {
                    row.definition
                        .implementation
                        .eq_ignore_ascii_case(&definition.implementation)
                        && row.definition.name.to_lowercase() == definition.name.to_lowercase()
                        && SAME_CLIENT.iter().all(|key| same(&row.definition, key))
                        && !here.contains(&row.link_id)
                });
            if let Some(row) = found {
                return Ok(Some(row.link_id));
            }
        }
        Ok(None)
    }
}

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

/// Why a download client can't be deleted: the indexers that name it.
pub(crate) fn in_use(indexers: &[String]) -> String {
    format!(
        "Download client is used by indexer(s): {}. Choose another client for them first.",
        indexers.join(", ")
    )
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

impl<const KIND: u8> ProviderKind for ClientKind<KIND> {
    type Options = ClientOptions;

    const PATH: &'static str = "downloadclient";
    const NOUN: &'static str = "download client";
    const API: ProviderApi = api_of(KIND);

    fn implementations() -> Vec<ProviderImplementation> {
        implementations()
            .iter()
            .map(|implementation| ProviderImplementation {
                implementation: implementation.implementation,
                implementation_name: implementation.implementation_name,
                config_contract: implementation.config_contract,
                protocol: implementation.protocol.as_str(),
                fields: implementation.fields(Self::LIBRARY),
                info_link: implementation.info_link(Self::LIBRARY),
                presets: Vec::new(),
                validate: Box::new(|settings| implementation.validate(Self::LIBRARY, settings)),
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
        let rows = downloads::download_clients(pool, Self::LIBRARY).await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.id, to_definition(row.definition)))
            .collect())
    }

    async fn get(pool: &PgPool, id: i32) -> Result<Option<Definition<ClientOptions>>, ApiError> {
        Ok(downloads::download_client(pool, id)
            .await?
            .filter(|row| row.library == Self::LIBRARY)
            .map(|row| to_definition(row.definition)))
    }

    async fn linked_enabled(pool: &PgPool, id: i32) -> Result<bool, ApiError> {
        let Some(saved) = downloads::download_client(pool, id)
            .await?
            .filter(|row| row.library == Self::LIBRARY)
        else {
            return Ok(false);
        };
        for other in [Library::Series, Library::Movies, Library::Music] {
            if other == Self::LIBRARY {
                continue;
            }
            for row in downloads::download_clients(pool, other).await? {
                if row.link_id == saved.link_id && row.definition.enable {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    async fn insert(
        pool: &PgPool,
        definition: &Definition<ClientOptions>,
    ) -> Result<i32, SaveProviderError> {
        let row = to_row(definition);
        let link = Self::link_for(pool, &row).await?;
        downloads::insert_download_client(pool, Self::LIBRARY, &row, link).await
    }

    async fn update(
        connection: &mut PgConnection,
        id: i32,
        definition: &Definition<ClientOptions>,
    ) -> Result<bool, SaveProviderError> {
        let shared = denkeeper_download::find_implementation(&definition.implementation)
            .map(|implementation| implementation.shared_settings())
            .unwrap_or_default();
        downloads::update_download_client(
            connection,
            Self::LIBRARY,
            id,
            &to_row(definition),
            &shared,
        )
        .await
    }

    /// Their tracked downloads go with them. Refused with 409 while an
    /// indexer names one of them as its client (the audit's I7).
    async fn delete(pool: &PgPool, ids: &[i32]) -> Result<(), ApiError> {
        let naming = downloads::indexers_naming_clients(pool, ids).await?;
        if !naming.is_empty() {
            return Err(ApiError::Conflict(in_use(&naming)));
        }
        downloads::delete_download_clients(pool, Self::LIBRARY, ids).await?;
        Ok(())
    }

    /// A movie or music copy is tested under Sonarr's setting names (D130), its
    /// failures named back.
    async fn test(_api: &ApiState, definition: &Definition<ClientOptions>) -> Vec<SettingsFailure> {
        let settings = if KIND == LIB_SHOWS {
            definition.settings.clone()
        } else {
            series_settings(&definition.settings)
        };
        match DownloadClient::new(
            &definition.implementation,
            &settings,
            definition.options.remove_completed_downloads,
        ) {
            Ok(client) if KIND == LIB_MOVIES => movie_failures(client.test().await),
            Ok(client) if KIND == LIB_MUSIC => music_failures(client.test().await),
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
