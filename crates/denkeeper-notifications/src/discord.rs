//! Discord (upstream's `Notifications/Discord`): settings fields, the
//! validator and posting to a channel webhook.

use denkeeper_provider::{
    FieldDefinition, FieldType, Privacy, SelectOption, SettingsFailure, ValueKind,
};
use serde_json::{Map, Value, json};

use crate::ConnectionError;
use crate::http;

/// `DiscordGrabFieldType`, in value order.
const GRAB_FIELDS: [&str; 13] = [
    "Overview",
    "Rating",
    "Genres",
    "Quality",
    "Group",
    "Size",
    "Links",
    "Release",
    "Poster",
    "Fanart",
    "Indexer",
    "CustomFormats",
    "CustomFormatScore",
];
/// `DiscordImportFieldType`.
const IMPORT_FIELDS: [&str; 15] = [
    "Overview",
    "Rating",
    "Genres",
    "Quality",
    "Codecs",
    "Group",
    "Size",
    "Languages",
    "Subtitles",
    "Links",
    "Release",
    "Poster",
    "Fanart",
    "CustomFormats",
    "CustomFormatScore",
];
/// `DiscordManualInteractionFieldType`.
const MANUAL_FIELDS: [&str; 10] = [
    "Overview",
    "Rating",
    "Genres",
    "Quality",
    "Group",
    "Size",
    "Links",
    "DownloadTitle",
    "Poster",
    "Fanart",
];

fn options(names: &[&str]) -> Vec<SelectOption> {
    names
        .iter()
        .zip(0..)
        .map(|(name, value)| SelectOption::new(value, name))
        .collect()
}

/// Upstream's default selections: every grab field, the import fields but
/// the custom format ones, every manual interaction field.
fn defaults(count: i64) -> Value {
    json!((0..count).collect::<Vec<i64>>())
}

pub(crate) fn fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new(
            "webHookUrl",
            "Webhook URL",
            FieldType::Textbox,
            ValueKind::Text,
            Value::Null,
        )
        .with_help_text("Discord channel webhook url")
        // The URL holds the webhook's token: masked (S5; upstream shows it).
        .with_privacy(Privacy::ApiKey),
        FieldDefinition::new(
            "username",
            "Username",
            FieldType::Textbox,
            ValueKind::Text,
            Value::Null,
        )
        .with_help_text("The username to post as, defaults to Discord webhook default")
        .with_privacy(Privacy::UserName),
        FieldDefinition::new(
            "avatar",
            "Avatar",
            FieldType::Textbox,
            ValueKind::Text,
            Value::Null,
        )
        .with_help_text("Change the avatar that is used for messages from this integration"),
        FieldDefinition::new(
            "author",
            "Author",
            FieldType::Textbox,
            ValueKind::Text,
            Value::Null,
        )
        .with_help_text(
            "Override the embed author that shows for this notification. Blank is instance name",
        ),
        FieldDefinition::new(
            "grabFields",
            "On Grab Fields",
            FieldType::Select,
            ValueKind::IntegerList,
            defaults(13),
        )
        .with_help_text("Change the fields that are passed in for this 'on grab' notification")
        .with_select_options(options(&GRAB_FIELDS)),
        FieldDefinition::new(
            "importFields",
            "On Import Fields",
            FieldType::Select,
            ValueKind::IntegerList,
            defaults(13),
        )
        .with_help_text("Change the fields that are passed in for this 'on import' notification")
        .with_select_options(options(&IMPORT_FIELDS)),
        FieldDefinition::new(
            "manualInteractionFields",
            "On Manual Interaction Fields",
            FieldType::Select,
            ValueKind::IntegerList,
            defaults(10),
        )
        .with_help_text(
            "Change the fields that are passed in for this 'on manual interation' notification",
        )
        .with_select_options(options(&MANUAL_FIELDS)),
    ]
}

/// `DiscordSettingsValidator`: the webhook URL is a valid URL.
pub(crate) fn validate(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let value = settings.get("webHookUrl").cloned().unwrap_or(Value::Null);
    let url = value.as_str().unwrap_or_default();
    if http::is_valid_url(url) {
        Vec::new()
    } else {
        vec![SettingsFailure::new(
            "WebHookUrl",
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

/// Upstream's `CreatePayload`: the message, the username and avatar when
/// set, and any embeds. Absent values are left out, as upstream's JSON
/// settings ignore nulls.
pub(crate) fn payload(
    settings: &Map<String, Value>,
    content: Option<&str>,
    embeds: Vec<Value>,
) -> Value {
    let mut payload = Map::new();
    if let Some(content) = content {
        payload.insert("content".to_owned(), Value::from(content));
    }
    if let Some(username) = text(settings, "username") {
        payload.insert("username".to_owned(), Value::from(username));
    }
    if let Some(avatar) = text(settings, "avatar") {
        payload.insert("avatar_url".to_owned(), Value::from(avatar));
    }
    if !embeds.is_empty() {
        payload.insert("embeds".to_owned(), Value::Array(embeds));
    }
    Value::Object(payload)
}

/// Upstream's `DiscordProxy.SendPayload`.
pub(crate) async fn send(
    settings: &Map<String, Value>,
    payload: &Value,
) -> Result<(), ConnectionError> {
    let url = text(settings, "webHookUrl")
        .ok_or_else(|| ConnectionError::Settings("no webhook URL".to_owned()))?;
    let response = http::client()?
        .post(url)
        .header("Accept", "application/json")
        .json(payload)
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
        let fields = fields();
        let names: Vec<_> = fields.iter().map(|field| field.name).collect();
        assert_eq!(
            names,
            [
                "webHookUrl",
                "username",
                "avatar",
                "author",
                "grabFields",
                "importFields",
                "manualInteractionFields"
            ]
        );
        assert_eq!(fields[4].select_options.len(), 13);
        assert_eq!(fields[5].default, json!((0..13).collect::<Vec<i64>>()));
    }

    #[test]
    fn the_webhook_url_must_be_a_url() {
        let mut settings = Map::new();
        settings.insert("webHookUrl".to_owned(), json!("not a url"));
        let failures = validate(&settings);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].message, "Invalid Url: 'not a url'");
        settings.insert(
            "webHookUrl".to_owned(),
            json!("https://discord.com/api/webhooks/1/x"),
        );
        assert!(
            validate(&settings).is_empty(),
            "a Discord webhook URL passes the validator"
        );
    }

    #[test]
    fn the_payload_names_the_poster_only_when_set() {
        let mut settings = Map::new();
        assert_eq!(
            payload(&settings, Some("hi"), Vec::new()),
            json!({"content": "hi"})
        );
        settings.insert("username".to_owned(), json!("Sonarr"));
        settings.insert("avatar".to_owned(), json!("https://x/a.png"));
        assert_eq!(
            payload(&settings, None, vec![json!({"title": "t"})]),
            json!({"username": "Sonarr", "avatar_url": "https://x/a.png", "embeds": [{"title": "t"}]})
        );
    }
}
