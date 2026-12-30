//! Webhook (upstream's `Notifications/Webhook`): settings fields, the
//! validator and sending a JSON payload by POST or PUT.

use denkeeper_provider::{
    FieldDefinition, FieldType, Privacy, SelectOption, SettingsFailure, ValueKind,
};
use serde_json::{Map, Value, json};

use crate::ConnectionError;
use crate::http;

/// `WebhookMethod`.
const POST: i64 = 1;
const PUT: i64 = 2;

pub(crate) fn fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new(
            "url",
            "Webhook URL",
            FieldType::Url,
            ValueKind::Text,
            Value::Null,
        ),
        FieldDefinition::new(
            "method",
            "Method",
            FieldType::Select,
            ValueKind::Integer,
            json!(POST),
        )
        .with_help_text("Which HTTP method to use submit to the Webservice")
        .with_select_options(vec![
            SelectOption::new(1, "POST"),
            SelectOption::new(2, "PUT"),
        ]),
        FieldDefinition::new(
            "username",
            "Username",
            FieldType::Textbox,
            ValueKind::Text,
            Value::Null,
        )
        .with_privacy(Privacy::UserName),
        FieldDefinition::new(
            "password",
            "Password",
            FieldType::Password,
            ValueKind::Text,
            Value::Null,
        )
        .with_privacy(Privacy::Password),
        FieldDefinition::new(
            "headers",
            "Headers",
            FieldType::KeyValueList,
            ValueKind::KeyValueList,
            json!([]),
        )
        // Headers carry tokens: their values masked (S5; upstream shows them).
        .with_privacy(Privacy::Password),
    ]
}

/// `WebhookSettingsValidator`: the URL is a valid URL.
pub(crate) fn validate(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let value = settings.get("url").cloned().unwrap_or(Value::Null);
    let url = value.as_str().unwrap_or_default();
    if http::is_valid_url(url) {
        Vec::new()
    } else {
        vec![SettingsFailure::new(
            "Url",
            format!("Invalid Url: '{url}'"),
            value,
            "UrlValidator",
        )]
    }
}

fn text<'a>(settings: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    settings
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

/// Upstream's `BuildTestPayload`: a grab of a made-up episode.
pub(crate) fn test_payload(instance_name: &str, application_url: &str) -> Value {
    json!({
        "series": {
            "id": 1,
            "title": "Test Title",
            "path": "C:\\testpath",
            "tvdbId": 1234,
            "tvMazeId": 0,
            "tmdbId": 0,
            "type": "standard",
            "year": 0,
            "tags": ["test-tag"]
        },
        "episodes": [{
            "id": 123,
            "episodeNumber": 1,
            "seasonNumber": 1,
            "title": "Test title",
            "seriesId": 0,
            "tvdbId": 0
        }],
        "eventType": "Test",
        "instanceName": instance_name,
        "applicationUrl": application_url
    })
}

/// Radarr's `BuildTestPayload` (D166), nulls left out.
pub(crate) fn movie_test_payload(instance_name: &str, application_url: &str) -> Value {
    json!({
        "movie": {
            "id": 1,
            "title": "Test Title",
            "year": 1970,
            "releaseDate": "1970-01-01",
            "folderPath": "C:\\testpath",
            "tmdbId": 0,
            "tags": ["test-tag"]
        },
        "remoteMovie": {
            "tmdbId": 1234,
            "imdbId": "5678",
            "title": "Test title",
            "year": 1970
        },
        "release": {
            "quality": "Test Quality",
            "qualityVersion": 1,
            "releaseGroup": "Test Group",
            "releaseTitle": "Test Title",
            "indexer": "Test Indexer",
            "size": 9_999_999,
            "customFormatScore": 0
        },
        "eventType": "Test",
        "instanceName": instance_name,
        "applicationUrl": application_url
    })
}

/// Lidarr's `BuildTestPayload` (D177): an artist and an album, nulls
/// left out as its serializer does.
pub(crate) fn music_test_payload(instance_name: &str, application_url: &str) -> Value {
    json!({
        "artist": {
            "id": 1,
            "name": "Test Name",
            "path": "C:\\testpath",
            "mbId": "aaaaa-aaa-aaaa-aaaaaa",
            "tags": ["test-tag"]
        },
        "albums": [{"id": 123, "title": "Test title"}],
        "eventType": "Test",
        "instanceName": instance_name,
        "applicationUrl": application_url
    })
}

/// Upstream's `WebhookProxy.SendWebhook`: the method, basic auth when a
/// username or password is set, and the extra headers.
pub(crate) async fn send(
    settings: &Map<String, Value>,
    payload: &Value,
) -> Result<(), ConnectionError> {
    let url =
        text(settings, "url").ok_or_else(|| ConnectionError::Settings("no URL".to_owned()))?;
    let client = http::client()?;
    let mut request = match settings
        .get("method")
        .and_then(Value::as_i64)
        .unwrap_or(POST)
    {
        POST => client.post(url),
        PUT => client.put(url),
        other => {
            return Err(ConnectionError::Settings(format!(
                "Invalid Webhook method {other}"
            )));
        }
    };
    request = request.header("Accept", "application/json").json(payload);
    let username = text(settings, "username");
    let password = text(settings, "password");
    if username.is_some() || password.is_some() {
        request = request.basic_auth(username.unwrap_or_default(), password);
    }
    for header in settings
        .get("headers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(key), Some(value)) = (header["key"].as_str(), header["value"].as_str()) {
            request = request.header(key, value);
        }
    }
    let response = request
        .send()
        .await
        .map_err(|error| ConnectionError::Unreachable(error.without_url().to_string()))?;
    http::check(response).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_follow_upstream() {
        let names: Vec<_> = fields().iter().map(|field| field.name).collect();
        assert_eq!(names, ["url", "method", "username", "password", "headers"]);
        assert!(fields()[3].is_secret(), "the webhook password is secret");
    }

    #[test]
    fn the_url_must_be_a_url() {
        let mut settings = Map::new();
        assert_eq!(validate(&settings)[0].message, "Invalid Url: ''");
        settings.insert("url".to_owned(), json!("http://10.0.0.2:5000/hook"));
        assert!(
            validate(&settings).is_empty(),
            "an http URL with an address and port passes the validator"
        );
    }

    #[test]
    fn test_payloads_carry_the_application_url() {
        let url = "https://media.example/arr";
        for payload in [
            test_payload("Denkeeper", url),
            movie_test_payload("Denkeeper", url),
            music_test_payload("Denkeeper", url),
        ] {
            assert_eq!(
                payload["applicationUrl"], url,
                "upstream's BuildTestPayload: {payload}"
            );
            assert_eq!(payload["instanceName"], "Denkeeper", "{payload}");
        }
    }
}
