//! Lidarr's download client settings (D177): Radarr's shape (D130) with
//! `music*` where Sonarr has `tv*`, Lidarr's categories and its 14 days
//! for a recent album. A music copy's settings are stored under Lidarr's
//! names; the clients and validators read them through
//! [`crate::series_settings`].

use denkeeper_provider::{FieldDefinition, SettingsFailure};
use serde_json::{Value, json};

use crate::movie_settings::SERIES_ONLY_SETTINGS;

/// Sonarr's setting and Lidarr's for the same thing; each copy has its
/// own.
pub const MUSIC_SETTINGS: &[(&str, &str)] = &[
    ("tvCategory", "musicCategory"),
    ("tvImportedCategory", "musicImportedCategory"),
    ("tvDirectory", "musicDirectory"),
    ("recentTvPriority", "recentMusicPriority"),
    ("olderTvPriority", "olderMusicPriority"),
];

/// The same in upstream's PascalCase, as failures name them.
const PROPERTIES: &[(&str, &str)] = &[
    ("TvCategory", "MusicCategory"),
    ("TvImportedCategory", "MusicImportedCategory"),
    ("TvDirectory", "MusicDirectory"),
    ("RecentTvPriority", "RecentMusicPriority"),
    ("OlderTvPriority", "OlderMusicPriority"),
];

/// Lidarr's default category per client.
fn music_category(implementation: &str) -> Value {
    match implementation {
        "Sabnzbd" => json!("music"),
        "Nzbget" => json!("Music"),
        _ => json!("lidarr"),
    }
}

/// Sonarr's fields of `implementation` as Lidarr has them.
#[must_use]
pub fn music_fields(implementation: &str, fields: Vec<FieldDefinition>) -> Vec<FieldDefinition> {
    fields
        .into_iter()
        .filter(|field| !SERIES_ONLY_SETTINGS.contains(&field.name))
        .map(|mut field| {
            if let Some((_, music)) = MUSIC_SETTINGS
                .iter()
                .find(|(series, _)| *series == field.name)
            {
                field.name = music;
            }
            match field.name {
                "musicCategory" => field.default = music_category(implementation),
                "recentMusicPriority" => {
                    field.help_text = Some(
                        "Priority to use when grabbing albums released within the last 14 days"
                            .to_owned(),
                    );
                }
                "olderMusicPriority" => {
                    field.help_text = Some(
                        "Priority to use when grabbing albums released over 14 days ago".to_owned(),
                    );
                }
                _ => {}
            }
            field
        })
        .collect()
}

/// Failures about Sonarr's settings renamed to Lidarr's, with Lidarr's
/// example in the URL base message.
#[must_use]
pub fn music_failures(failures: Vec<SettingsFailure>) -> Vec<SettingsFailure> {
    failures
        .into_iter()
        .map(|mut failure| {
            failure.message = failure
                .message
                .replace("(ie: '/sonarr')", "(ie: '/lidarr')");
            if let Some((_, music)) = PROPERTIES
                .iter()
                .find(|(series, _)| *series == failure.property_name)
            {
                failure.property_name = (*music).to_owned();
            }
            failure
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{find_implementation, is_library_setting, series_settings};
    use denkeeper_profiles::Library;
    use serde_json::Map;

    #[test]
    fn clients_have_lidarrs_names_and_defaults() {
        let qbittorrent = find_implementation("QBittorrent").unwrap();
        let fields = qbittorrent.fields(Library::Music);
        let names: Vec<&str> = fields.iter().map(|field| field.name).collect();
        assert!(
            names.contains(&"musicCategory"),
            "qBittorrent's music fields include Lidarr's category: {names:?}"
        );
        assert!(
            names.contains(&"musicImportedCategory"),
            "qBittorrent's music fields include Lidarr's imported category: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name.starts_with("tv")),
            "no series field shows for music: {names:?}"
        );
        assert!(
            !names.contains(&"addSeriesTags") && !names.contains(&"seedTimeType"),
            "Lidarr has no series tags or seed time type: {names:?}"
        );
        let default = |implementation: &str| {
            find_implementation(implementation)
                .unwrap()
                .fields(Library::Music)
                .into_iter()
                .find(|field| field.name == "musicCategory")
                .unwrap()
                .default
        };
        assert_eq!(default("QBittorrent"), json!("lidarr"));
        assert_eq!(default("Sabnzbd"), json!("music"));
        assert_eq!(default("Nzbget"), json!("Music"));
        let recent = fields
            .iter()
            .find(|field| field.name == "recentMusicPriority")
            .unwrap();
        assert!(
            recent.help_text.as_deref().unwrap().contains("14 days"),
            "the recent priority help says what recent means: {:?}",
            recent.help_text
        );
    }

    #[test]
    fn music_settings_validate_under_lidarrs_names() {
        let qbittorrent = find_implementation("QBittorrent").unwrap();
        let mut settings = Map::new();
        settings.insert("host".to_owned(), json!("qbit"));
        settings.insert("port".to_owned(), json!(8080));
        settings.insert("musicCategory".to_owned(), json!("/music"));
        let failures = qbittorrent.validate(Library::Music, &settings);
        let names: Vec<&str> = failures
            .iter()
            .map(|failure| failure.property_name.as_str())
            .collect();
        assert_eq!(names, ["MusicCategory"]);
        settings.insert("urlBase".to_owned(), json!("http://qbit/"));
        let failures = qbittorrent.validate(Library::Music, &settings);
        let url_base = failures
            .iter()
            .find(|failure| failure.property_name == "UrlBase")
            .unwrap();
        assert_eq!(url_base.message, "Must be a valid URL path (ie: '/lidarr')");
        assert_eq!(series_settings(&settings)["tvCategory"], "/music");
        assert!(
            is_library_setting("musicDirectory"),
            "the music directory is a library setting"
        );
    }
}
