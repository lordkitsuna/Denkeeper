//! Radarr's connection settings (D131): Sonarr's fields with Radarr's
//! differences, per implementation. Discord's field lists have `Tags`,
//! Telegram links to TMDb, IMDb and Trakt without a link preview, Emby /
//! Jellyfin maps movie paths; Webhook is the same.

use denkeeper_provider::{FieldDefinition, SelectOption, SettingsFailure};
use serde_json::{Map, Value, json};

/// Settings each library's copy has its own of (never shared between
/// linked copies): the ones whose options or meaning differ per app.
pub const LIBRARY_SETTINGS: &[&str] = &[
    "grabFields",
    "importFields",
    "manualInteractionFields",
    "metadataLinks",
    "linkPreview",
    "mapFrom",
    "mapTo",
];

/// Radarr's `DiscordGrabFieldType`, in value order.
const GRAB_FIELDS: [&str; 14] = [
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
    "Tags",
];

/// Radarr's `DiscordImportFieldType`.
const IMPORT_FIELDS: [&str; 16] = [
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
    "Tags",
    "CustomFormats",
    "CustomFormatScore",
];

/// Radarr's `DiscordManualInteractionFieldType`.
const MANUAL_FIELDS: [&str; 11] = [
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
    "Tags",
];

fn options(names: &[&str]) -> Vec<SelectOption> {
    names
        .iter()
        .zip(0..)
        .map(|(name, value)| SelectOption::new(value, name))
        .collect()
}

/// The first `count` values: Radarr's default selections (every grab and
/// manual interaction field; the import fields up to `Tags`).
fn first(count: i64) -> Value {
    json!((0..count).collect::<Vec<i64>>())
}

/// Sonarr's fields of `implementation` as Radarr has them.
#[must_use]
pub fn movie_fields(implementation: &str, fields: Vec<FieldDefinition>) -> Vec<FieldDefinition> {
    fields
        .into_iter()
        .filter(|field| !(implementation == "Telegram" && field.name == "linkPreview"))
        .map(|mut field| {
            match (implementation, field.name) {
                ("Discord", "author") => field.advanced = true,
                ("Discord", "grabFields") => {
                    field.select_options = options(&GRAB_FIELDS);
                    field.default = first(14);
                    field.advanced = true;
                }
                ("Discord", "importFields") => {
                    field.select_options = options(&IMPORT_FIELDS);
                    field.default = first(14);
                    field.advanced = true;
                }
                ("Discord", "manualInteractionFields") => {
                    field.select_options = options(&MANUAL_FIELDS);
                    field.default = first(11);
                    field.advanced = true;
                }
                ("Telegram", "includeInstanceNameInTitle") | ("MediaBrowser", "urlBase") => {
                    field.advanced = true;
                }
                ("Telegram", "metadataLinks") => {
                    field.help_text =
                        Some("Add links to movie metadata when sending notifications".to_owned());
                    // Radarr's `MetadataLinkType`, with `FieldOption` labels.
                    field.select_options = vec![
                        SelectOption::labelled(0, "TMDb", 7),
                        SelectOption::labelled(1, "IMDb", 10),
                        SelectOption::labelled(2, "Trakt", 13),
                    ];
                }
                ("MediaBrowser", "mapFrom") => {
                    field.help_text = Some("Denkeeper path, used to modify movie paths when Emby/Jellyfin sees library path location differently from Denkeeper (Requires 'Update Library')".to_owned());
                    field.advanced = true;
                }
                ("MediaBrowser", "mapTo") => {
                    field.help_text = Some("Emby/Jellyfin path, used to modify movie paths when Emby/Jellyfin sees library path location differently from Denkeeper (Requires 'Update Library')".to_owned());
                    field.advanced = true;
                }
                _ => {}
            }
            field
        })
        .collect()
}

/// Radarr's validator from Sonarr's failures: Telegram has no link
/// preview and three link types; Emby / Jellyfin checks the URL base
/// before the path mapping, with Radarr's example.
#[must_use]
pub fn movie_failures(
    implementation: &str,
    settings: &Map<String, Value>,
    failures: Vec<SettingsFailure>,
) -> Vec<SettingsFailure> {
    match implementation {
        "Telegram" => {
            let mut failures: Vec<SettingsFailure> = failures
                .into_iter()
                .filter(|failure| {
                    failure.property_name != "LinkPreview"
                        && failure.property_name != "MetadataLinks"
                })
                .collect();
            let links: Vec<i64> = settings
                .get("metadataLinks")
                .and_then(Value::as_array)
                .map(|links| links.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default();
            for link in &links {
                if !(0..3).contains(link) {
                    failures.push(SettingsFailure::new(
                        "MetadataLinks",
                        format!("MetadataLink is not valid: {link}"),
                        json!(links),
                        "CustomValidator",
                    ));
                }
            }
            failures
        }
        "MediaBrowser" => {
            let rank = |failure: &SettingsFailure| match failure.property_name.as_str() {
                "Host" => 0,
                "ApiKey" => 1,
                "UrlBase" => 2,
                "MapFrom" => 3,
                "MapTo" => 4,
                _ => 5,
            };
            let mut failures: Vec<SettingsFailure> = failures
                .into_iter()
                .map(|mut failure| {
                    failure.message = failure
                        .message
                        .replace("(ie: '/sonarr')", "(ie: '/radarr')");
                    failure
                })
                .collect();
            failures.sort_by_key(rank);
            failures
        }
        _ => failures,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find_implementation;
    use denkeeper_profiles::Library;

    #[test]
    fn discord_and_telegram_have_radarrs_options() {
        let discord = find_implementation("Discord")
            .unwrap()
            .fields(Library::Movies);
        let import = discord
            .iter()
            .find(|field| field.name == "importFields")
            .unwrap();
        assert_eq!(import.select_options[13].name, "Tags");
        assert_eq!(import.default, first(14));
        assert!(
            import.advanced,
            "Radarr's Discord import fields are advanced"
        );
        let telegram = find_implementation("Telegram")
            .unwrap()
            .fields(Library::Movies);
        assert!(
            telegram.iter().all(|field| field.name != "linkPreview"),
            "Radarr's Telegram has no link preview field"
        );
        let links = telegram
            .iter()
            .find(|field| field.name == "metadataLinks")
            .unwrap();
        assert_eq!(links.select_options[0].name, "TMDb");
        assert_eq!(links.select_options[0].hint.as_deref(), Some("(0)"));
    }

    #[test]
    fn telegram_and_emby_validate_as_radarr() {
        let telegram = find_implementation("Telegram").unwrap();
        let Value::Object(settings) =
            json!({"botToken": "t", "chatId": "c", "metadataLinks": [3], "linkPreview": 2})
        else {
            unreachable!()
        };
        let failures = telegram.validate(Library::Movies, &settings);
        let messages: Vec<&str> = failures
            .iter()
            .map(|failure| failure.message.as_str())
            .collect();
        assert_eq!(messages, ["MetadataLink is not valid: 3"]);
        let emby = find_implementation("MediaBrowser").unwrap();
        let Value::Object(settings) =
            json!({"host": "emby", "apiKey": "k", "urlBase": "http://x", "mapFrom": "/a"})
        else {
            unreachable!()
        };
        let failures = emby.validate(Library::Movies, &settings);
        let names: Vec<&str> = failures
            .iter()
            .map(|failure| failure.property_name.as_str())
            .collect();
        assert_eq!(names, ["UrlBase", "MapTo"]);
        assert_eq!(
            failures[0].message,
            "Must be a valid URL path (ie: '/radarr')"
        );
    }
}
