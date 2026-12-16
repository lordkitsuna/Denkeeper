//! [`Connections`]: `/api/v5/connection` as a provider kind (upstream's
//! `Sonarr.Api.V5/Connections`: `ConnectionController`, `ConnectionResource`).

use denkeeper_db::SaveProviderError;
use denkeeper_db::connections::{self, ConnectionDefinition};
use denkeeper_db::sqlx::PgPool;
use denkeeper_notifications::{Connection, Event, find_implementation, implementations};
use denkeeper_provider::SettingsFailure;
use serde_json::{Map, Value};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::provider_routes::{Definition, ProviderImplementation, ProviderKind};
use crate::api::series_add::Failures;

pub(crate) struct Connections;

/// `ConnectionResource`'s own properties: the events turned on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ConnectionOptions {
    pub events: Vec<Event>,
    pub include_health_warnings: bool,
}

impl ConnectionOptions {
    fn names(&self) -> Vec<String> {
        Event::ALL
            .iter()
            .filter(|event| self.events.contains(event))
            .map(|event| event.name().to_owned())
            .collect()
    }

    fn from_names(names: &[String], include_health_warnings: bool) -> Self {
        Self {
            events: Event::ALL
                .into_iter()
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

impl ProviderKind for Connections {
    type Options = ConnectionOptions;

    const PATH: &'static str = "connection";
    const NOUN: &'static str = "connection";
    const BULK: bool = false;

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

    /// Upstream's `NotificationDefinition` defaults: nothing turned on.
    fn default_options(_implementation: &ProviderImplementation) -> ConnectionOptions {
        ConnectionOptions::default()
    }

    fn options_from_body(
        body: &Value,
        _implementation: &ProviderImplementation,
    ) -> Result<ConnectionOptions, ApiError> {
        let mut events = Vec::new();
        for event in Event::ALL {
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
            map.insert("link".to_owned(), Value::from(found.link));
        }
        for event in Event::ALL {
            map.insert(
                format!("on{}", event.name()),
                Value::Bool(options.events.contains(&event)),
            );
        }
        map.insert(
            "includeHealthWarnings".to_owned(),
            Value::Bool(options.include_health_warnings),
        );
        for event in Event::ALL {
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
        Ok(connections::connections(pool)
            .await?
            .into_iter()
            .map(|row| (row.id, to_definition(row.definition)))
            .collect())
    }

    async fn get(
        pool: &PgPool,
        id: i32,
    ) -> Result<Option<Definition<ConnectionOptions>>, ApiError> {
        Ok(connections::connection(pool, id)
            .await?
            .map(|row| to_definition(row.definition)))
    }

    async fn insert(
        pool: &PgPool,
        definition: &Definition<ConnectionOptions>,
    ) -> Result<i32, SaveProviderError> {
        connections::insert_connection(pool, &to_row(definition)).await
    }

    async fn update(
        pool: &PgPool,
        id: i32,
        definition: &Definition<ConnectionOptions>,
    ) -> Result<bool, SaveProviderError> {
        connections::update_connection(pool, id, &to_row(definition)).await
    }

    async fn delete(pool: &PgPool, ids: &[i32]) -> Result<(), ApiError> {
        connections::delete_connections(pool, ids).await?;
        Ok(())
    }

    /// Sends the implementation's test message.
    async fn test(definition: &Definition<ConnectionOptions>) -> Vec<SettingsFailure> {
        match Connection::new(&definition.implementation, &definition.settings) {
            Ok(connection) => connection.test().await,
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
        assert!(Connections::is_enabled(&options));
        assert!(Connections::options_from_body(&json!({"onGrab": "yes"}), implementation).is_err());
        let json = Connections::options_json(&options, Some(implementation));
        assert_eq!(
            json["link"],
            "https://support.discordapp.com/hc/en-us/articles/228383668-Intro-to-Webhooks"
        );
        assert_eq!(json["supportsOnManualInteractionRequired"], true);
        assert_eq!(json["onRename"], false);
    }
}
