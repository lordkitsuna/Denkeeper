//! The blackholes' settings, fields and upstream's validators.
// Ported from Sonarr's TorrentBlackholeSettings.cs and
// UsenetBlackholeSettings.cs (Copyright (c) Team Sonarr, GPLv3).

use denkeeper_provider::FieldDefinition;
use denkeeper_provider::FieldType;
use denkeeper_provider::SettingsFailure;
use denkeeper_provider::ValueKind;
use serde::Deserialize;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

use crate::os_path;

/// Upstream's `TorrentBlackholeSettings` and `UsenetBlackholeSettings`
/// together: the drop folder is `torrentFolder` or `nzbFolder`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct BlackholeSettings {
    pub torrent_folder: Option<String>,
    pub nzb_folder: Option<String>,
    pub watch_folder: Option<String>,
    pub save_magnet_files: bool,
    pub magnet_file_extension: String,
    pub read_only: bool,
}

impl Default for BlackholeSettings {
    fn default() -> Self {
        Self {
            torrent_folder: None,
            nzb_folder: None,
            watch_folder: None,
            save_magnet_files: false,
            magnet_file_extension: ".magnet".to_owned(),
            read_only: true,
        }
    }
}

impl BlackholeSettings {
    pub(crate) fn from_stored(stored: &Map<String, Value>) -> Result<Self, serde_json::Error> {
        let mut known = Map::new();
        for (key, value) in stored {
            if !value.is_null() {
                known.insert(key.clone(), value.clone());
            }
        }
        serde_json::from_value(Value::Object(known))
    }
}

/// Upstream's `BlackholeFolderHelpText` for `extension`.
fn folder_help(extension: &str) -> String {
    format!("Folder in which Denkeeper will store the {extension} file")
}

fn watch_folder() -> FieldDefinition {
    FieldDefinition::new(
        "watchFolder",
        "Watch Folder",
        FieldType::Path,
        ValueKind::Text,
        Value::Null,
    )
    .with_help_text("Folder from which Denkeeper should import completed downloads")
}

pub(crate) fn torrent_fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new("torrentFolder", "Torrent Folder", FieldType::Path, ValueKind::Text, Value::Null)
            .with_help_text(&folder_help(".torrent")),
        watch_folder(),
        FieldDefinition::new("saveMagnetFiles", "Save Magnet Files", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Save the magnet link if no .torrent file is available (only useful if the download client supports magnets saved to a file)"),
        FieldDefinition::new("magnetFileExtension", "Save Magnet Files Extension", FieldType::Textbox, ValueKind::Text, json!(".magnet"))
            .with_help_text("Extension to use for magnet links, defaults to '.magnet'"),
        FieldDefinition::new("readOnly", "Read Only", FieldType::Checkbox, ValueKind::Bool, json!(true))
            .with_help_text("Instead of moving files this will instruct Denkeeper to Copy or Hardlink (depending on settings/system configuration)"),
    ]
}

pub(crate) fn usenet_fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new(
            "nzbFolder",
            "Nzb Folder",
            FieldType::Path,
            ValueKind::Text,
            Value::Null,
        )
        .with_help_text(&folder_help(".nzb")),
        watch_folder(),
    ]
}

/// FluentValidation's `IsValidPath`: a rooted path.
fn path_failure(
    stored: &Map<String, Value>,
    field: &str,
    property: &str,
) -> Option<SettingsFailure> {
    let value = stored.get(field).cloned().unwrap_or(Value::Null);
    let valid = value
        .as_str()
        .is_some_and(|path| !path.trim().is_empty() && os_path::is_rooted(path));
    (!valid)
        .then(|| SettingsFailure::new(property, "Invalid Path".to_owned(), value, "PathValidator"))
}

/// Upstream's `TorrentBlackholeSettingsValidator`.
pub(crate) fn torrent_validate(stored: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures: Vec<SettingsFailure> = path_failure(stored, "torrentFolder", "TorrentFolder")
        .into_iter()
        .collect();
    let extension = stored
        .get("magnetFileExtension")
        .cloned()
        .unwrap_or(json!(".magnet"));
    if extension.as_str().is_none_or(|text| text.trim().is_empty()) {
        failures.push(SettingsFailure::new(
            "MagnetFileExtension",
            "'Magnet File Extension' must not be empty.".to_owned(),
            extension,
            "NotEmptyValidator",
        ));
    }
    failures
}

/// Upstream's `UsenetBlackholeSettingsValidator`.
pub(crate) fn usenet_validate(stored: &Map<String, Value>) -> Vec<SettingsFailure> {
    path_failure(stored, "nzbFolder", "NzbFolder")
        .into_iter()
        .chain(path_failure(stored, "watchFolder", "WatchFolder"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validators_follow_upstream() {
        let ok = json!({"torrentFolder": "/drop", "watchFolder": "/done"});
        assert!(
            torrent_validate(ok.as_object().unwrap()).is_empty(),
            "both folders set pass the validator"
        );
        let bad = json!({"torrentFolder": "drop", "magnetFileExtension": ""});
        let names: Vec<String> = torrent_validate(bad.as_object().unwrap())
            .into_iter()
            .map(|failure| failure.property_name)
            .collect();
        assert_eq!(names, ["TorrentFolder", "MagnetFileExtension"]);
        let usenet = json!({"nzbFolder": "/drop"});
        let names: Vec<String> = usenet_validate(usenet.as_object().unwrap())
            .into_iter()
            .map(|failure| failure.property_name)
            .collect();
        assert_eq!(names, ["WatchFolder"]);
        let settings = BlackholeSettings::from_stored(&Map::new()).unwrap();
        assert!(
            settings.read_only,
            "blackhole folders are read-only by default"
        );
        assert_eq!(settings.magnet_file_extension, ".magnet");
    }
}
