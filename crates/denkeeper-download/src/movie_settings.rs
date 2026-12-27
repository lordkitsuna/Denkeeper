//! Radarr's download client settings (D130): the same clients with
//! `movie*` where Sonarr has `tv*`, movie help texts and defaults, and
//! without qBittorrent's series tags and seed time type. A movie copy's
//! settings are stored under Radarr's names; the clients and validators,
//! written for Sonarr's, read them through [`series_settings`].

use denkeeper_provider::{FieldDefinition, SettingsFailure};
use serde_json::{Map, Value, json};

use crate::music_settings::MUSIC_SETTINGS;

/// Sonarr's setting and Radarr's for the same thing; each copy has its own
/// (a library setting, never shared between linked copies).
pub const LIBRARY_SETTINGS: &[(&str, &str)] = &[
    ("tvCategory", "movieCategory"),
    ("tvImportedCategory", "movieImportedCategory"),
    ("tvDirectory", "movieDirectory"),
    ("recentTvPriority", "recentMoviePriority"),
    ("olderTvPriority", "olderMoviePriority"),
];

/// The same in upstream's PascalCase, as failures name them.
const PROPERTIES: &[(&str, &str)] = &[
    ("TvCategory", "MovieCategory"),
    ("TvImportedCategory", "MovieImportedCategory"),
    ("TvDirectory", "MovieDirectory"),
    ("RecentTvPriority", "RecentMoviePriority"),
    ("OlderTvPriority", "OlderMoviePriority"),
];

/// Sonarr's settings Radarr's clients don't have.
pub const SERIES_ONLY_SETTINGS: &[&str] = &["addSeriesTags", "seedTimeType"];

/// Whether `name` is one library's own setting (any app's name).
#[must_use]
pub fn is_library_setting(name: &str) -> bool {
    SERIES_ONLY_SETTINGS.contains(&name)
        || LIBRARY_SETTINGS
            .iter()
            .chain(MUSIC_SETTINGS)
            .any(|(series, other)| *series == name || *other == name)
}

/// Radarr's default category per client.
fn movie_category(implementation: &str) -> Value {
    match implementation {
        "Sabnzbd" => json!("movies"),
        "Nzbget" => json!("Movies"),
        _ => json!("radarr"),
    }
}

/// Sonarr's fields of `implementation` as Radarr has them.
#[must_use]
pub fn movie_fields(implementation: &str, fields: Vec<FieldDefinition>) -> Vec<FieldDefinition> {
    fields
        .into_iter()
        .filter(|field| !SERIES_ONLY_SETTINGS.contains(&field.name))
        .map(|mut field| {
            if let Some((_, movies)) = LIBRARY_SETTINGS
                .iter()
                .find(|(series, _)| *series == field.name)
            {
                field.name = movies;
            }
            match field.name {
                "movieCategory" => field.default = movie_category(implementation),
                "recentMoviePriority" => {
                    field.help_text = Some(
                        "Priority to use when grabbing movies that aired within the last 21 days"
                            .to_owned(),
                    );
                }
                "olderMoviePriority" => {
                    field.help_text = Some(
                        "Priority to use when grabbing movies that aired over 21 days ago"
                            .to_owned(),
                    );
                }
                _ => {}
            }
            field
        })
        .collect()
}

/// A movie or music copy's settings under Sonarr's names, for the
/// clients and validators.
#[must_use]
pub fn series_settings(settings: &Map<String, Value>) -> Map<String, Value> {
    settings
        .iter()
        .map(|(name, value)| {
            let name = LIBRARY_SETTINGS
                .iter()
                .chain(MUSIC_SETTINGS)
                .find(|(_, other)| other == name)
                .map_or(name.as_str(), |(series, _)| series);
            (name.to_owned(), value.clone())
        })
        .collect()
}

/// Failures about Sonarr's settings renamed to Radarr's, with Radarr's
/// example in the URL base message (its `ValidUrlBase` says `/radarr`).
#[must_use]
pub fn movie_failures(failures: Vec<SettingsFailure>) -> Vec<SettingsFailure> {
    failures
        .into_iter()
        .map(|mut failure| {
            failure.message = failure
                .message
                .replace("(ie: '/sonarr')", "(ie: '/radarr')");
            if let Some((_, movies)) = PROPERTIES
                .iter()
                .find(|(series, _)| *series == failure.property_name)
            {
                failure.property_name = (*movies).to_owned();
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
    fn qbittorrent_has_radarrs_names_and_defaults() {
        let qbittorrent = find_implementation("QBittorrent").unwrap();
        let fields = qbittorrent.fields(Library::Movies);
        let names: Vec<&str> = fields.iter().map(|field| field.name).collect();
        assert!(
            names.contains(&"movieCategory"),
            "qBittorrent's movie fields include Radarr's category: {names:?}"
        );
        assert!(
            names.contains(&"movieImportedCategory"),
            "qBittorrent's movie fields include Radarr's imported category: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name.starts_with("tv")),
            "no series field shows for movies: {names:?}"
        );
        assert!(
            !names.contains(&"addSeriesTags") && !names.contains(&"seedTimeType"),
            "Radarr has no series tags or seed time type: {names:?}"
        );
        let category = fields
            .iter()
            .find(|field| field.name == "movieCategory")
            .unwrap();
        assert_eq!(category.default, json!("radarr"));
        let sabnzbd = find_implementation("Sabnzbd")
            .unwrap()
            .fields(Library::Movies);
        let category = sabnzbd
            .iter()
            .find(|field| field.name == "movieCategory")
            .unwrap();
        assert_eq!(category.default, json!("movies"));
    }

    #[test]
    fn movie_settings_validate_under_radarrs_names() {
        let qbittorrent = find_implementation("QBittorrent").unwrap();
        let mut settings = Map::new();
        settings.insert("host".to_owned(), json!("qbit"));
        settings.insert("port".to_owned(), json!(8080));
        settings.insert("movieCategory".to_owned(), json!("/movies"));
        let failures = qbittorrent.validate(Library::Movies, &settings);
        let names: Vec<&str> = failures
            .iter()
            .map(|failure| failure.property_name.as_str())
            .collect();
        assert_eq!(names, ["MovieCategory"]);
        settings.insert("urlBase".to_owned(), json!("http://qbit/"));
        let failures = qbittorrent.validate(Library::Movies, &settings);
        let url_base = failures
            .iter()
            .find(|failure| failure.property_name == "UrlBase")
            .unwrap();
        assert_eq!(url_base.message, "Must be a valid URL path (ie: '/radarr')");
        assert_eq!(series_settings(&settings)["tvCategory"], "/movies");
        assert!(
            is_library_setting("movieDirectory") && !is_library_setting("host"),
            "the movie directory is a library setting, the host is not"
        );
    }
}
