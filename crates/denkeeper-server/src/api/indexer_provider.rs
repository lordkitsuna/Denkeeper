//! [`Indexers`]: `/api/v5/indexer` as a provider kind (upstream's
//! `IndexerController` and `IndexerResource`), [`MovieIndexers`]:
//! Radarr's `/api/v3/indexer` (D129), and [`MusicIndexers`]: Lidarr's
//! `/api/v1/indexer` (D177). Each library has its own copy of an indexer;
//! a copy saved through any API brings its linked copies' shared fields
//! along.

use denkeeper_db::SaveProviderError;
use denkeeper_db::downloads;
use denkeeper_db::indexers::{self, IndexerDefinition};
use denkeeper_db::sqlx::{PgConnection, PgPool};
use denkeeper_indexers::{Indexer, SHARED_SETTINGS, implementations};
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

/// The indexers of one library (a `LIB_*` value).
pub(crate) struct IndexerKind<const KIND: u8>;

/// The shows' indexers, `/api/v5/indexer`.
pub(crate) type Indexers = IndexerKind<LIB_SHOWS>;
/// The movies' indexers, Radarr's `/api/v3/indexer`.
pub(crate) type MovieIndexers = IndexerKind<LIB_MOVIES>;
/// The music's indexers, Lidarr's `/api/v1/indexer`.
pub(crate) type MusicIndexers = IndexerKind<LIB_MUSIC>;

impl<const KIND: u8> IndexerKind<KIND> {
    const LIBRARY: Library = library_of(KIND);

    /// Another library's copy to link a new one to: same implementation,
    /// name (ignoring case), URL, API path and key, in a link with no copy
    /// here yet; the shows' first, then the movies', then the music's.
    /// Prowlarr adds an indexer to each app this way.
    pub(crate) async fn link_for(
        pool: &PgPool,
        definition: &IndexerDefinition,
    ) -> Result<Option<i32>, denkeeper_db::sqlx::Error> {
        let here: Vec<i32> = indexers::indexers(pool, Self::LIBRARY)
            .await?
            .iter()
            .map(|row| row.link_id)
            .collect();
        let same = |row: &IndexerDefinition, key: &str| {
            row.settings.get(key).unwrap_or(&Value::Null)
                == definition.settings.get(key).unwrap_or(&Value::Null)
        };
        for other in [Library::Series, Library::Movies, Library::Music] {
            if other == Self::LIBRARY {
                continue;
            }
            let found = indexers::indexers(pool, other)
                .await?
                .into_iter()
                .find(|row| {
                    row.definition
                        .implementation
                        .eq_ignore_ascii_case(&definition.implementation)
                        && row.definition.name.to_lowercase() == definition.name.to_lowercase()
                        && ["baseUrl", "apiPath", "apiKey"]
                            .iter()
                            .all(|key| same(&row.definition, key))
                        && !here.contains(&row.link_id)
                });
            if let Some(row) = found {
                return Ok(Some(row.link_id));
            }
        }
        Ok(None)
    }
}

/// `IndexerResource`'s own properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IndexerOptions {
    pub enable_rss: bool,
    pub enable_automatic_search: bool,
    pub enable_interactive_search: bool,
    pub protocol: String,
    pub priority: i32,
    pub season_search_maximum_single_episode_age: i32,
    /// 0 for any client, as upstream.
    pub download_client_id: i32,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct IndexerBody {
    enable_rss: bool,
    enable_automatic_search: bool,
    enable_interactive_search: bool,
    priority: i32,
    season_search_maximum_single_episode_age: i32,
    download_client_id: i32,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct IndexerBulk {
    enable_rss: Option<bool>,
    enable_automatic_search: Option<bool>,
    enable_interactive_search: Option<bool>,
    priority: Option<i32>,
    season_search_maximum_single_episode_age: Option<i32>,
}

fn invalid(error: &serde_json::Error) -> ApiError {
    ApiError::BadRequest(format!("Invalid indexer: {error}"))
}

fn to_definition(row: IndexerDefinition) -> Definition<IndexerOptions> {
    Definition {
        name: row.name,
        implementation: row.implementation,
        config_contract: row.config_contract,
        settings: row.settings,
        tags: row.tags,
        options: IndexerOptions {
            enable_rss: row.enable_rss,
            enable_automatic_search: row.enable_automatic_search,
            enable_interactive_search: row.enable_interactive_search,
            protocol: row.protocol,
            priority: row.priority,
            season_search_maximum_single_episode_age: row.season_search_maximum_single_episode_age,
            download_client_id: row.download_client_id.unwrap_or(0),
        },
    }
}

fn to_row(definition: &Definition<IndexerOptions>) -> IndexerDefinition {
    let options = &definition.options;
    IndexerDefinition {
        name: definition.name.clone(),
        implementation: definition.implementation.clone(),
        config_contract: definition.config_contract.clone(),
        settings: definition.settings.clone(),
        enable_rss: options.enable_rss,
        enable_automatic_search: options.enable_automatic_search,
        enable_interactive_search: options.enable_interactive_search,
        protocol: options.protocol.clone(),
        priority: options.priority,
        season_search_maximum_single_episode_age: options.season_search_maximum_single_episode_age,
        download_client_id: Some(options.download_client_id).filter(|id| *id > 0),
        tags: definition.tags.clone(),
    }
}

impl<const KIND: u8> ProviderKind for IndexerKind<KIND> {
    type Options = IndexerOptions;

    const PATH: &'static str = "indexer";
    const NOUN: &'static str = "indexer";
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
                presets: implementation.presets(Self::LIBRARY),
                validate: Box::new(|settings| implementation.validate(Self::LIBRARY, settings)),
            })
            .collect()
    }

    /// Upstream's `IndexerDefinition` defaults; templates are not enabled.
    fn default_options(implementation: &ProviderImplementation) -> IndexerOptions {
        IndexerOptions {
            enable_rss: false,
            enable_automatic_search: false,
            enable_interactive_search: false,
            protocol: implementation.protocol.to_owned(),
            priority: 25,
            season_search_maximum_single_episode_age: 0,
            download_client_id: 0,
        }
    }

    fn options_from_body(
        body: &Value,
        implementation: &ProviderImplementation,
    ) -> Result<IndexerOptions, ApiError> {
        let body: IndexerBody = denkeeper_api::case_insensitive::from_value(body.clone())
            .map_err(|error| invalid(&error))?;
        Ok(IndexerOptions {
            enable_rss: body.enable_rss,
            enable_automatic_search: body.enable_automatic_search,
            enable_interactive_search: body.enable_interactive_search,
            protocol: implementation.protocol.to_owned(),
            priority: body.priority,
            // Radarr and Lidarr have no season searches.
            season_search_maximum_single_episode_age: if KIND == LIB_SHOWS {
                body.season_search_maximum_single_episode_age
            } else {
                0
            },
            download_client_id: body.download_client_id,
        })
    }

    async fn validate_options(
        api: &ApiState,
        options: &IndexerOptions,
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
        if options.season_search_maximum_single_episode_age < 0 {
            failures.add(
                "SeasonSearchMaximumSingleEpisodeAge",
                "GreaterThanOrEqualValidator",
                format!(
                    "'Season Search Maximum Single Episode Age' must be greater than or equal to '0'. You entered {}.",
                    options.season_search_maximum_single_episode_age
                ),
                json!(options.season_search_maximum_single_episode_age),
            );
        }
        if options.download_client_id != 0
            && downloads::download_client(&api.pool, options.download_client_id)
                .await?
                .is_none_or(|client| client.library != Self::LIBRARY)
        {
            failures.add(
                "DownloadClientId",
                "DownloadClientExistsValidator",
                "Download Client does not exist".to_owned(),
                json!(options.download_client_id),
            );
        }
        Ok(())
    }

    /// `supportsRss` and `supportsSearch` come from the implementation:
    /// both Newznab and Torznab have them. Radarr's and Lidarr's resources
    /// have no `seasonSearchMaximumSingleEpisodeAge`.
    fn options_json(
        options: &IndexerOptions,
        implementation: Option<&ProviderImplementation>,
    ) -> Map<String, Value> {
        let supported = implementation.is_some();
        let mut value = json!({
            "enableRss": options.enable_rss,
            "enableAutomaticSearch": options.enable_automatic_search,
            "enableInteractiveSearch": options.enable_interactive_search,
            "supportsRss": supported,
            "supportsSearch": supported,
            "protocol": options.protocol,
            "priority": options.priority,
            "seasonSearchMaximumSingleEpisodeAge": options.season_search_maximum_single_episode_age,
            "downloadClientId": options.download_client_id,
        });
        if KIND != LIB_SHOWS
            && let Value::Object(map) = &mut value
        {
            map.remove("seasonSearchMaximumSingleEpisodeAge");
        }
        match value {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    /// Upstream's `IndexerDefinition.Enable`: any of the three.
    fn is_enabled(options: &IndexerOptions) -> bool {
        options.enable_rss || options.enable_automatic_search || options.enable_interactive_search
    }

    fn apply_bulk(options: &mut IndexerOptions, body: &Value) -> Result<(), ApiError> {
        let bulk: IndexerBulk = denkeeper_api::case_insensitive::from_value(body.clone())
            .map_err(|error| invalid(&error))?;
        options.enable_rss = bulk.enable_rss.unwrap_or(options.enable_rss);
        options.enable_automatic_search = bulk
            .enable_automatic_search
            .unwrap_or(options.enable_automatic_search);
        options.enable_interactive_search = bulk
            .enable_interactive_search
            .unwrap_or(options.enable_interactive_search);
        options.priority = bulk.priority.unwrap_or(options.priority);
        if KIND == LIB_SHOWS {
            options.season_search_maximum_single_episode_age = bulk
                .season_search_maximum_single_episode_age
                .unwrap_or(options.season_search_maximum_single_episode_age);
        }
        Ok(())
    }

    async fn list(pool: &PgPool) -> Result<Vec<(i32, Definition<IndexerOptions>)>, ApiError> {
        let rows = indexers::indexers(pool, Self::LIBRARY).await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.id, to_definition(row.definition)))
            .collect())
    }

    async fn get(pool: &PgPool, id: i32) -> Result<Option<Definition<IndexerOptions>>, ApiError> {
        Ok(indexers::indexer(pool, Self::LIBRARY, id)
            .await?
            .map(|row| to_definition(row.definition)))
    }

    async fn linked_enabled(pool: &PgPool, id: i32) -> Result<bool, ApiError> {
        let Some(saved) = indexers::indexer(pool, Self::LIBRARY, id).await? else {
            return Ok(false);
        };
        for other in [Library::Series, Library::Movies, Library::Music] {
            if other == Self::LIBRARY {
                continue;
            }
            for row in indexers::indexers(pool, other).await? {
                let copy = &row.definition;
                if row.link_id == saved.link_id
                    && (copy.enable_rss
                        || copy.enable_automatic_search
                        || copy.enable_interactive_search)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    async fn insert(
        pool: &PgPool,
        definition: &Definition<IndexerOptions>,
    ) -> Result<i32, SaveProviderError> {
        let row = to_row(definition);
        let link = Self::link_for(pool, &row).await?;
        indexers::insert_indexer(pool, Self::LIBRARY, &row, link).await
    }

    async fn update(
        connection: &mut PgConnection,
        id: i32,
        definition: &Definition<IndexerOptions>,
    ) -> Result<bool, SaveProviderError> {
        indexers::update_indexer(
            connection,
            Self::LIBRARY,
            id,
            &to_row(definition),
            SHARED_SETTINGS,
        )
        .await
    }

    async fn delete(pool: &PgPool, ids: &[i32]) -> Result<(), ApiError> {
        indexers::delete_indexers(pool, Self::LIBRARY, ids).await?;
        Ok(())
    }

    async fn test(
        _api: &ApiState,
        definition: &Definition<IndexerOptions>,
    ) -> Vec<SettingsFailure> {
        match Indexer::new_for(
            Self::LIBRARY,
            &definition.implementation,
            &definition.settings,
        ) {
            Ok(indexer) => indexer.test().await,
            Err(error) => vec![SettingsFailure::new(
                "",
                format!(
                    "Unable to connect to indexer: {error}. Check the log surrounding this error for details"
                ),
                Value::Null,
                "PredicateValidator",
            )],
        }
    }

    /// `newznabCategories`: the indexer's categories as select options.
    async fn action(name: &str, definition: &Definition<IndexerOptions>) -> Value {
        if name != "newznabCategories" {
            return Value::Null;
        }
        match Indexer::new_for(
            Self::LIBRARY,
            &definition.implementation,
            &definition.settings,
        ) {
            Ok(indexer) => indexer.category_options().await,
            Err(_) => Value::Null,
        }
    }
}
