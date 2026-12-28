//! [`Connections`]: `/api/v5/connection` as a provider kind (upstream's
//! `Sonarr.Api.V5/Connections`: `ConnectionController`, `ConnectionResource`),
//! [`MovieConnections`]: Radarr's `/api/v3/notification` (D131), and
//! [`MusicConnections`]: Lidarr's `/api/v1/notification` (D177). Each
//! library has its own copy of a connection; a copy saved through any API
//! brings its linked copies' name and shared settings along.

use denkeeper_db::SaveProviderError;
use denkeeper_db::connections::{self, ConnectionDefinition};
use denkeeper_db::sqlx::{PgConnection, PgPool};
use denkeeper_notifications::{Connection, Event, find_implementation, implementations};
use denkeeper_profiles::Library;
use denkeeper_provider::SettingsFailure;
use serde_json::{Map, Value};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::provider_routes::{
    Definition, LIB_MOVIES, LIB_MUSIC, LIB_SHOWS, ProviderApi, ProviderImplementation,
    ProviderKind, api_of, library_of,
};
use crate::api::series_add::Failures;

/// The connections of one library (a `LIB_*` value).
pub(crate) struct ConnectionKind<const KIND: u8>;

/// The shows' connections, `/api/v5/connection`.
pub(crate) type Connections = ConnectionKind<LIB_SHOWS>;
/// The movies' connections, Radarr's `/api/v3/notification`.
pub(crate) type MovieConnections = ConnectionKind<LIB_MOVIES>;
/// The music's connections, Lidarr's `/api/v1/notification`.
pub(crate) type MusicConnections = ConnectionKind<LIB_MUSIC>;

/// Every library's events, each once.
fn every_event() -> impl Iterator<Item = Event> {
    let mut events: Vec<Event> = Vec::new();
    for event in Event::ALL
        .into_iter()
        .chain(Event::MOVIES)
        .chain(Event::MUSIC)
    {
        if !events.contains(&event) {
            events.push(event);
        }
    }
    events.into_iter()
}

impl<const KIND: u8> ConnectionKind<KIND> {
    const LIBRARY: Library = library_of(KIND);

    /// Another library's copy to link a new one to: same implementation,
    /// name (ignoring case) and the shared settings both have, in a link
    /// with no copy here yet; the shows' first, then the movies', then the
    /// music's.
    pub(crate) async fn link_for(
        pool: &PgPool,
        definition: &ConnectionDefinition,
    ) -> Result<Option<i32>, denkeeper_db::sqlx::Error> {
        let Some(implementation) = find_implementation(&definition.implementation) else {
            return Ok(None);
        };
        let shared = implementation.shared_settings();
        let here: Vec<i32> = connections::connections(pool, Self::LIBRARY)
            .await?
            .iter()
            .map(|row| row.link_id)
            .collect();
        // A setting one library lacks (the music's Telegram has no
        // instance name) doesn't keep copies apart.
        let same = |row: &ConnectionDefinition, key: &str| match (
            row.settings.get(key),
            definition.settings.get(key),
        ) {
            (Some(theirs), Some(ours)) => theirs == ours,
            _ => true,
        };
        for other in [Library::Series, Library::Movies, Library::Music] {
            if other == Self::LIBRARY {
                continue;
            }
            let found = connections::connections(pool, other)
                .await?
                .into_iter()
                .find(|row| {
                    row.definition
                        .implementation
                        .eq_ignore_ascii_case(&definition.implementation)
                        && row.definition.name.to_lowercase() == definition.name.to_lowercase()
                        && shared.iter().all(|key| same(&row.definition, key))
                        && !here.contains(&row.link_id)
                });
            if let Some(row) = found {
                return Ok(Some(row.link_id));
            }
        }
        Ok(None)
    }
}

/// `ConnectionResource`'s own properties: the events turned on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ConnectionOptions {
    pub events: Vec<Event>,
    pub include_health_warnings: bool,
}

impl ConnectionOptions {
    fn names(&self) -> Vec<String> {
        every_event()
            .filter(|event| self.events.contains(event))
            .map(|event| event.name().to_owned())
            .collect()
    }

    fn from_names(names: &[String], include_health_warnings: bool) -> Self {
        Self {
            events: every_event()
                .filter(|event| names.iter().any(|name| name == event.name()))
                .collect(),
            include_health_warnings,
        }
    }
}

fn to_definition(row: ConnectionDefinition) -> Definition<ConnectionOptions> {
    let options = ConnectionOptions::from_names(&row.events, row.include_health_warnings);
    Definition {
        name: row.name,
        implementation: row.implementation,
        config_contract: row.config_contract,
        settings: row.settings,
        tags: row.tags,
        options,
    }
}

fn to_row(definition: &Definition<ConnectionOptions>) -> ConnectionDefinition {
    ConnectionDefinition {
        name: definition.name.clone(),
        implementation: definition.implementation.clone(),
        config_contract: definition.config_contract.clone(),
        settings: definition.settings.clone(),
        events: definition.options.names(),
        include_health_warnings: definition.options.include_health_warnings,
        tags: definition.tags.clone(),
    }
}

/// The resource's boolean named `key`, matched as upstream's binder does
/// (any letter case); absent is false.
fn flag(body: &Value, key: &str) -> Result<Option<bool>, ApiError> {
    let Some(object) = body.as_object() else {
        return Ok(None);
    };
    match object
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
    {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(other) => Err(ApiError::BadRequest(format!(
            "Invalid connection: '{key}' must be true or false, not {other}"
        ))),
    }
}

impl<const KIND: u8> ProviderKind for ConnectionKind<KIND> {
    type Options = ConnectionOptions;

    /// Radarr's and Lidarr's route is `notification`.
    const PATH: &'static str = if KIND == LIB_SHOWS {
        "connection"
    } else {
        "notification"
    };
    const NOUN: &'static str = "connection";
    const BULK: bool = false;
    const API: ProviderApi = api_of(KIND);

    fn implementations() -> Vec<ProviderImplementation> {
        implementations()
            .iter()
            .map(|implementation| ProviderImplementation {
                implementation: implementation.implementation,
                implementation_name: implementation.implementation_name,
                config_contract: implementation.config_contract,
                protocol: "",
                fields: implementation.fields(Self::LIBRARY),
                info_link: implementation.info_link(Self::LIBRARY),
                presets: Vec::new(),
                validate: Box::new(|settings| implementation.validate(Self::LIBRARY, settings)),
            })
            .collect()
    }

    /// Upstream's `NotificationDefinition` defaults: nothing turned on.
    fn default_options(_implementation: &ProviderImplementation) -> ConnectionOptions {
        ConnectionOptions::default()
    }

    fn options_from_body(
        body: &Value,
        _implementation: &ProviderImplementation,
    ) -> Result<ConnectionOptions, ApiError> {
        let mut events = Vec::new();
        for &event in Event::of(Self::LIBRARY) {
            if flag(body, &format!("on{}", event.name()))? == Some(true) {
                events.push(event);
            }
        }
        Ok(ConnectionOptions {
            events,
            include_health_warnings: flag(body, "includeHealthWarnings")?.unwrap_or(false),
        })
    }

    async fn validate_options(
        _api: &ApiState,
        _options: &ConnectionOptions,
        _failures: &mut Failures,
    ) -> Result<(), ApiError> {
        Ok(())
    }

    /// The `on…` flags, `includeHealthWarnings`, and from the implementation
    /// its `link` and `supportsOn…` flags.
    fn options_json(
        options: &ConnectionOptions,
        implementation: Option<&ProviderImplementation>,
    ) -> Map<String, Value> {
        let found = implementation.and_then(|i| find_implementation(i.implementation));
        let mut map = Map::new();
        if let Some(found) = found {
            map.insert(
                "link".to_owned(),
                Value::from(found.link_for(Self::LIBRARY)),
            );
        }
        for &event in Event::of(Self::LIBRARY) {
            map.insert(
                format!("on{}", event.name()),
                Value::Bool(options.events.contains(&event)),
            );
        }
        map.insert(
            "includeHealthWarnings".to_owned(),
            Value::Bool(options.include_health_warnings),
        );
        for &event in Event::of(Self::LIBRARY) {
            map.insert(
                format!("supportsOn{}", event.name()),
                Value::Bool(found.is_some_and(|found| found.supports.event(event))),
            );
        }
        map
    }

    /// Upstream's `NotificationDefinition.Enable`: any event turned on.
    fn is_enabled(options: &ConnectionOptions) -> bool {
        !options.events.is_empty()
    }

    /// No bulk routes (`BULK` is false).
    fn apply_bulk(_options: &mut ConnectionOptions, _body: &Value) -> Result<(), ApiError> {
        Ok(())
    }

    async fn list(pool: &PgPool) -> Result<Vec<(i32, Definition<ConnectionOptions>)>, ApiError> {
        Ok(connections::connections(pool, Self::LIBRARY)
            .await?
            .into_iter()
            .map(|row| (row.id, to_definition(row.definition)))
            .collect())
    }

    async fn get(
        pool: &PgPool,
        id: i32,
    ) -> Result<Option<Definition<ConnectionOptions>>, ApiError> {
        Ok(connections::connection(pool, Self::LIBRARY, id)
            .await?
            .map(|row| to_definition(row.definition)))
    }

    /// A linked copy is enabled when it has events of its own (D131).
    async fn linked_enabled(pool: &PgPool, id: i32) -> Result<bool, ApiError> {
        let Some(saved) = connections::connection(pool, Self::LIBRARY, id).await? else {
            return Ok(false);
        };
        for other in [Library::Series, Library::Movies, Library::Music] {
            if other == Self::LIBRARY {
                continue;
            }
            for row in connections::connections(pool, other).await? {
                if row.link_id == saved.link_id && !row.definition.events.is_empty() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    async fn insert(
        pool: &PgPool,
        definition: &Definition<ConnectionOptions>,
    ) -> Result<i32, SaveProviderError> {
        let row = to_row(definition);
        let link = Self::link_for(pool, &row).await?;
        connections::insert_connection(pool, Self::LIBRARY, &row, link).await
    }

    async fn update(
        connection: &mut PgConnection,
        id: i32,
        definition: &Definition<ConnectionOptions>,
    ) -> Result<bool, SaveProviderError> {
        let shared = find_implementation(&definition.implementation)
            .map(|implementation| implementation.shared_settings())
            .unwrap_or_default();
        connections::update_connection(connection, Self::LIBRARY, id, &to_row(definition), &shared)
            .await
    }

    async fn delete(pool: &PgPool, ids: &[i32]) -> Result<(), ApiError> {
        connections::delete_connections(pool, Self::LIBRARY, ids).await?;
        Ok(())
    }

    /// Sends the implementation's test message (Radarr's for a movie copy, D166;
    /// Lidarr's for a music copy, D177), with the general settings'
    /// Application URL as upstream's `BuildTestPayload` has it.
    async fn test(
        api: &ApiState,
        definition: &Definition<ConnectionOptions>,
    ) -> Vec<SettingsFailure> {
        let url = match crate::import::script_import::application_url(&api.pool).await {
            Ok(url) => url,
            Err(error) => {
                tracing::warn!(%error, "application URL not read; the test sends none");
                String::new()
            }
        };
        match Connection::new(&definition.implementation, &definition.settings) {
            Ok(connection) if KIND == LIB_MOVIES => connection.test_movies(&url).await,
            Ok(connection) if KIND == LIB_MUSIC => connection.test_music(&url).await,
            Ok(connection) => connection.test(&url).await,
            Err(error) => vec![SettingsFailure::new(
                "",
                format!("Unknown exception: {error}"),
                Value::Null,
                "PredicateValidator",
            )],
        }
    }

    /// Neither has actions.
    async fn action(_name: &str, _definition: &Definition<ConnectionOptions>) -> Value {
        Value::Null
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flags_read_in_any_case_and_store_by_name() {
        let body = json!({"onGrab": true, "ONDOWNLOAD": true, "onUpgrade": false, "includeHealthWarnings": true});
        let implementation = &Connections::implementations()[0];
        let options = Connections::options_from_body(&body, implementation).unwrap();
        assert_eq!(options.events, [Event::Grab, Event::Download]);
        assert_eq!(options.names(), ["Grab", "Download"]);
        assert!(
            Connections::is_enabled(&options),
            "a connection with an event turned on is enabled"
        );
        assert!(
            Connections::options_from_body(&json!({"onGrab": "yes"}), implementation).is_err(),
            "an event flag that isn't a boolean is refused"
        );
        let json = Connections::options_json(&options, Some(implementation));
        assert_eq!(
            json["link"],
            "https://support.discordapp.com/hc/en-us/articles/228383668-Intro-to-Webhooks"
        );
        assert_eq!(json["supportsOnManualInteractionRequired"], true);
        assert_eq!(json["onRename"], false);
    }
}
