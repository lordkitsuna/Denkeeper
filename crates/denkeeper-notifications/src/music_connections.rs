//! Lidarr's connection settings (D177): Sonarr's fields with Lidarr's
//! differences, per implementation. Discord's field lists are Lidarr's
//! and it has no manual interaction fields; Telegram has no instance
//! name or metadata links; Emby / Jellyfin maps no paths; Webhook is the
//! same.

use denkeeper_provider::{FieldDefinition, SelectOption, SettingsFailure};
use serde_json::{Value, json};

/// Lidarr's `DiscordGrabFieldType`, in value order.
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

/// Lidarr's `DiscordImportFieldType`.
const IMPORT_FIELDS: [&str; 10] = [
    "Overview", "Rating", "Genres", "Quality", "Group", "Size", "Links", "Release", "Poster",
    "Fanart",
];

/// Sonarr's settings Lidarr's implementations don't have.
const NOT_IN_LIDARR: &[(&str, &str)] = &[
    ("Discord", "manualInteractionFields"),
    ("Telegram", "includeInstanceNameInTitle"),
    ("Telegram", "metadataLinks"),
    ("Telegram", "linkPreview"),
    ("MediaBrowser", "mapFrom"),
    ("MediaBrowser", "mapTo"),
];

fn options(names: &[&str]) -> Vec<SelectOption> {
    names
        .iter()
        .zip(0..)
        .map(|(name, value)| SelectOption::new(value, name))
        .collect()
}

/// Every option selected: Lidarr's defaults.
fn all(count: i64) -> Value {
    json!((0..count).collect::<Vec<i64>>())
}

/// Sonarr's fields of `implementation` as Lidarr has them.
#[must_use]
pub fn music_fields(implementation: &str, fields: Vec<FieldDefinition>) -> Vec<FieldDefinition> {
    fields
        .into_iter()
        .filter(|field| !NOT_IN_LIDARR.contains(&(implementation, field.name)))
        .map(|mut field| {
            match (implementation, field.name) {
                ("Discord", "author") => {
                    field.label = "Host".to_owned();
                    field.help_text = Some(
                        "Override the Host that shows for this notification, Blank is machine name"
                            .to_owned(),
                    );
                    field.advanced = true;
                }
                ("Discord", "grabFields") => {
                    field.select_options = options(&GRAB_FIELDS);
                    field.default = all(13);
                    field.advanced = true;
                }
                ("Discord", "importFields") => {
                    field.help_text = Some(
                        "Change the fields that are passed for this 'on import' notification"
                            .to_owned(),
                    );
                    field.select_options = options(&IMPORT_FIELDS);
                    field.default = all(10);
                    field.advanced = true;
                }
                ("MediaBrowser", "urlBase") => field.advanced = true,
                _ => {}
            }
            field
        })
        .collect()
}

/// Lidarr's validator from Sonarr's failures: nothing about the settings
/// it lacks; Emby / Jellyfin's URL base message with Lidarr's example.
#[must_use]
pub fn music_failures(
    implementation: &str,
    failures: Vec<SettingsFailure>,
) -> Vec<SettingsFailure> {
    const ABSENT: &[&str] = &["LinkPreview", "MetadataLinks", "MapFrom", "MapTo"];
    failures
        .into_iter()
        .filter(|failure| !ABSENT.contains(&failure.property_name.as_str()))
        .map(|mut failure| {
            if implementation == "MediaBrowser" {
                failure.message = failure
                    .message
                    .replace("(ie: '/sonarr')", "(ie: '/lidarr')");
            }
            failure
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find_implementation;
    use denkeeper_profiles::Library;

    #[test]
    fn discord_telegram_and_emby_have_lidarrs_fields() {
        let discord = find_implementation("Discord")
            .unwrap()
            .fields(Library::Music);
        let names: Vec<&str> = discord.iter().map(|field| field.name).collect();
        assert_eq!(
            names,
            [
                "webHookUrl",
                "username",
                "avatar",
                "author",
                "grabFields",
                "importFields"
            ]
        );
        assert_eq!(discord[3].label, "Host");
        assert_eq!(discord[5].select_options.len(), 10);
        assert_eq!(discord[5].default, all(10));
        let telegram = find_implementation("Telegram")
            .unwrap()
            .fields(Library::Music);
        let names: Vec<&str> = telegram.iter().map(|field| field.name).collect();
        assert_eq!(
            names,
            [
                "botToken",
                "chatId",
                "topicId",
                "sendSilently",
                "includeAppNameInTitle"
            ]
        );
        let emby = find_implementation("MediaBrowser")
            .unwrap()
            .fields(Library::Music);
        assert!(
            emby.iter().all(|field| !field.name.starts_with("map")),
            "Lidarr's Emby has no path mapping fields"
        );
    }

    #[test]
    fn emby_validates_with_lidarrs_example() {
        let emby = find_implementation("MediaBrowser").unwrap();
        let Value::Object(settings) = json!({"host": "emby", "apiKey": "k", "urlBase": "http://x"})
        else {
            unreachable!()
        };
        let failures = emby.validate(Library::Music, &settings);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].property_name, "UrlBase");
        assert_eq!(
            failures[0].message,
            "Must be a valid URL path (ie: '/lidarr')"
        );
    }
}
