//! Newznab and Torznab settings: the fields, upstream's validators (the
//! shows' from Sonarr, the movies' from Radarr; D129), and the settings
//! read from stored field values.

use denkeeper_parser::language::Language;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_profiles::Library;
use denkeeper_provider::FieldDefinition;
use denkeeper_provider::FieldType;
use denkeeper_provider::Privacy;
use denkeeper_provider::SelectOption;
use denkeeper_provider::SettingsFailure;
use denkeeper_provider::ValueKind;
use serde::Deserialize;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

/// Which of the two upstream implementations; Torznab is Newznab's API with
/// torrent attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Newznab,
    Torznab,
}

/// Settings a linked copy in the other library shares (D129): how to reach
/// the indexer and what it is, not what to search it for. Not the multi
/// languages: Sonarr's and Radarr's language ids differ (D134).
pub const SHARED_SETTINGS: &[&str] = &[
    "baseUrl",
    "apiPath",
    "apiKey",
    "additionalParameters",
    "failDownloads",
    "minimumSeeders",
    "seedCriteria.seedRatio",
    "seedCriteria.seedTime",
    "rejectBlocklistedTorrentHashesWhileGrabbing",
];

/// Radarr's hosts that need an API key (Newznab only); Lidarr's too.
const RADARR_API_KEY_HOSTS: &[&str] = &[
    "nzbs.org",
    "nzb.su",
    "dognzb.cr",
    "nzbplanet.net",
    "nzbid.org",
    "nzbndx.com",
    "nzbindex.in",
];

/// Hosts upstream requires an API key for (Newznab only).
const API_KEY_HOSTS: &[&str] = &[
    "nzbs.org",
    "nzb.life",
    "dognzb.cr",
    "nzbplanet.net",
    "nzbid.org",
    "nzbndx.com",
    "nzbindex.in",
];

/// Upstream's `NewznabSettings` plus `TorznabSettings`' own fields.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewznabSettings {
    pub base_url: String,
    pub api_path: String,
    pub api_key: Option<String>,
    pub categories: Vec<i32>,
    /// The shows' only.
    #[serde(default)]
    pub anime_categories: Vec<i32>,
    #[serde(default)]
    pub anime_standard_format_search: bool,
    /// The movies' only: searches leave out the year.
    #[serde(default)]
    pub remove_year: bool,
    /// The movies' Torznab only: `IndexerFlags` bits, any of which a
    /// release must have.
    #[serde(default)]
    pub required_flags: Vec<i32>,
    pub additional_parameters: Option<String>,
    #[serde(default)]
    pub multi_languages: Vec<i32>,
    #[serde(default)]
    pub fail_downloads: Vec<i32>,
    /// Torznab only.
    #[serde(default)]
    pub minimum_seeders: i32,
    #[serde(rename = "seedCriteria.seedRatio", default)]
    pub seed_ratio: Option<f64>,
    /// Minutes.
    #[serde(rename = "seedCriteria.seedTime", default)]
    pub seed_time: Option<i32>,
    #[serde(rename = "seedCriteria.seasonPackSeedGoal", default)]
    pub season_pack_seed_goal: i32,
    #[serde(rename = "seedCriteria.seasonPackSeedRatio", default)]
    pub season_pack_seed_ratio: Option<f64>,
    #[serde(rename = "seedCriteria.seasonPackSeedTime", default)]
    pub season_pack_seed_time: Option<i32>,
    /// The music's only: days before an album's release date a release
    /// may be grabbed; `None` for no limit.
    #[serde(default)]
    pub early_release_limit: Option<i32>,
    /// The music's Torznab only: minutes to seed a discography.
    #[serde(rename = "seedCriteria.discographySeedTime", default)]
    pub discography_seed_time: Option<i32>,
    /// Torznab only: a fetched torrent whose hash the indexer didn't give
    /// is checked against the blocklist before it is sent (upstream's
    /// `EnsureReleaseIsNotBlocklisted`).
    #[serde(default)]
    pub reject_blocklisted_torrent_hashes_while_grabbing: bool,
    /// The shows' Torznab only: `failDownloads` also checks a grabbed
    /// torrent file's list (upstream's
    /// `EnsureTorrentDoesNotContainRejectedFiles`).
    #[serde(default)]
    pub reject_torrent_files_with_blocked_extensions_while_grabbing: bool,
}

impl std::fmt::Debug for NewznabSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NewznabSettings")
            .field("base_url", &self.base_url)
            .field("api_path", &self.api_path)
            .field("categories", &self.categories)
            .field("anime_categories", &self.anime_categories)
            .finish_non_exhaustive()
    }
}

impl NewznabSettings {
    /// The settings from stored field values, defaults filling gaps.
    pub fn from_stored(
        flavor: Flavor,
        stored: &Map<String, Value>,
    ) -> Result<Self, serde_json::Error> {
        Self::from_stored_for(flavor, Library::Series, stored)
    }

    /// [`NewznabSettings::from_stored`] for a library's copy: the movies'
    /// defaults fill a movie copy's gaps (D129).
    pub fn from_stored_for(
        flavor: Flavor,
        library: Library,
        stored: &Map<String, Value>,
    ) -> Result<Self, serde_json::Error> {
        let mut full = Map::new();
        for definition in fields(flavor, library) {
            let value = stored
                .get(definition.name)
                .cloned()
                .unwrap_or(definition.default);
            full.insert(definition.name.to_owned(), value);
        }
        // Stored base URLs may be null; upstream treats that as empty.
        if full.get("baseUrl").is_some_and(Value::is_null) {
            full.insert("baseUrl".to_owned(), json!(""));
        }
        if full.get("apiPath").is_some_and(Value::is_null) {
            full.insert("apiPath".to_owned(), json!(""));
        }
        serde_json::from_value(Value::Object(full))
    }
}

/// The fields in upstream's order, English labels and help text.
pub(crate) fn fields(flavor: Flavor, library: Library) -> Vec<FieldDefinition> {
    match library {
        Library::Movies => return radarr_fields(flavor),
        Library::Music => return lidarr_fields(flavor),
        Library::Series => {}
    }
    let fail_default = match flavor {
        Flavor::Newznab => json!([]),
        Flavor::Torznab => json!([0, 1]),
    };
    let mut fields = vec![
        FieldDefinition::new("baseUrl", "URL", FieldType::Textbox, ValueKind::Text, Value::Null),
        FieldDefinition::new("apiPath", "API Path", FieldType::Textbox, ValueKind::Text, json!("/api"))
            .with_help_text("Path to the api, usually /api")
            .advanced(),
        FieldDefinition::new("apiKey", "API Key", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::ApiKey),
        FieldDefinition::new("categories", "Categories", FieldType::Select, ValueKind::IntegerList, json!([5030, 5040]))
            .with_help_text("Drop down list, leave blank to disable standard/daily shows")
            .with_options_action("newznabCategories"),
        FieldDefinition::new("animeCategories", "Anime Categories", FieldType::Select, ValueKind::IntegerList, json!([]))
            .with_help_text("Drop down list, leave blank to disable anime")
            .with_options_action("newznabCategories"),
        FieldDefinition::new(
            "animeStandardFormatSearch",
            "Anime Standard Format Search",
            FieldType::Checkbox,
            ValueKind::Bool,
            json!(false),
        )
        .with_help_text("Also search for anime using the standard numbering"),
        FieldDefinition::new("additionalParameters", "Additional Parameters", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Please note if you change the category you will have to add required/restricted rules about the subgroups to avoid foreign language releases.")
            .advanced(),
        FieldDefinition::new("multiLanguages", "Multi Languages", FieldType::Select, ValueKind::IntegerList, json!([]))
            .with_help_text("What languages are normally in a multi release on this indexer?")
            .with_select_options(language_options()),
        FieldDefinition::new("failDownloads", "Fail Downloads", FieldType::Select, ValueKind::IntegerList, fail_default)
            .with_help_text("While processing completed downloads Denkeeper will treat these selected filetypes as failed downloads. Set 'Additional Rejected File Extensions' in Media Management settings")
            .with_select_options(vec![
                SelectOption::labelled(0, "Executables", 7),
                SelectOption::labelled(1, "Potentially Dangerous", 10),
                SelectOption::labelled(2, "User Defined Extensions", 13),
            ]),
    ];
    if flavor == Flavor::Torznab {
        fields.extend([
            FieldDefinition::new("minimumSeeders", "Minimum Seeders", FieldType::Number, ValueKind::Integer, json!(1))
                .with_help_text("Minimum number of seeders required."),
            FieldDefinition::new("seedCriteria.seedRatio", "Seed Ratio", FieldType::Number, ValueKind::OptionalFloat, Value::Null)
                .with_help_text("The ratio a torrent should reach before stopping, empty uses the download client's default. Ratio should be at least 1.0 and follow the indexers rules"),
            FieldDefinition::new("seedCriteria.seedTime", "Seed Time", FieldType::Number, ValueKind::OptionalInteger, Value::Null)
                .with_unit("minutes")
                .with_help_text("The time a torrent should be seeded before stopping, empty uses the download client's default"),
            FieldDefinition::new(
                "seedCriteria.seasonPackSeedGoal",
                "Seeding Goal for Season Packs",
                FieldType::Select,
                ValueKind::Integer,
                json!(0),
            )
            .with_help_text("Choose whether to use different seeding goals for season packs")
            .with_select_options(vec![
                SelectOption::labelled(0, "Use Standard Goals", 7),
                SelectOption::labelled(1, "Use Season Pack Goals", 9),
            ]),
            FieldDefinition::new(
                "seedCriteria.seasonPackSeedRatio",
                "Season Pack Seed Ratio",
                FieldType::Number,
                ValueKind::OptionalFloat,
                Value::Null,
            )
            .with_help_text("The ratio a season pack torrent should reach before stopping, empty uses the download client's default. Ratio should be at least 1.0 and follow the indexers rules"),
            FieldDefinition::new(
                "seedCriteria.seasonPackSeedTime",
                "Season Pack Seed Time",
                FieldType::Number,
                ValueKind::OptionalInteger,
                Value::Null,
            )
            .with_unit("minutes")
            .with_help_text("The time a season pack torrent should be seeded before stopping, empty uses the download client's default"),
            FieldDefinition::new(
                "rejectBlocklistedTorrentHashesWhileGrabbing",
                "Reject Blocklisted Torrent Hashes While Grabbing",
                FieldType::Checkbox,
                ValueKind::Bool,
                json!(false),
            )
            .with_help_text("If a torrent is blocked by hash it may not properly be rejected during RSS/Search for some indexers, enabling this will allow it to be rejected after the torrent is grabbed, but before it is sent to the client."),
            FieldDefinition::new(
                "rejectTorrentFilesWithBlockedExtensionsWhileGrabbing",
                "Reject Torrent Files with Blocked Extensions",
                FieldType::Checkbox,
                ValueKind::Bool,
                json!(false),
            )
            .with_help_text("Also apply 'Fail Downloads' setting when grabbing torrent files. This will reject torrents that contain any blocked extension regardless of a valid media file being present."),
        ]);
    }
    fields
}

/// Radarr's `NewznabSettings` and `TorznabSettings` fields.
fn radarr_fields(flavor: Flavor) -> Vec<FieldDefinition> {
    let mut fields = vec![
        FieldDefinition::new("baseUrl", "URL", FieldType::Textbox, ValueKind::Text, Value::Null),
        FieldDefinition::new("apiPath", "API Path", FieldType::Textbox, ValueKind::Text, json!("/api"))
            .with_help_text("Path to the api, usually /api")
            .advanced(),
        FieldDefinition::new("apiKey", "API Key", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::ApiKey),
        FieldDefinition::new(
            "categories",
            "Categories",
            FieldType::Select,
            ValueKind::IntegerList,
            json!([2000, 2010, 2020, 2030, 2040, 2045, 2050, 2060]),
        )
        .with_help_text("Drop down list, at least one category must be selected.")
        .with_options_action("newznabCategories"),
        FieldDefinition::new("additionalParameters", "Additional Parameters", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Additional Newznab parameters")
            .advanced(),
        FieldDefinition::new("multiLanguages", "Multi Languages", FieldType::Select, ValueKind::IntegerList, json!([]))
            .with_help_text("What languages are normally in a multi release on this indexer?")
            .with_select_options(movie_language_options())
            .advanced(),
        FieldDefinition::new("failDownloads", "Fail Downloads", FieldType::Select, ValueKind::IntegerList, json!([]))
            .with_help_text("While processing completed downloads Denkeeper will treat these selected filetypes as failed downloads.")
            .with_select_options(vec![
                SelectOption::labelled(0, "Executables", 7),
                SelectOption::labelled(1, "Potentially Dangerous", 10),
            ])
            .advanced(),
        FieldDefinition::new("removeYear", "Remove year from search query", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Should Denkeeper remove the year after the title when searching this indexer?")
            .advanced(),
    ];
    if flavor == Flavor::Torznab {
        fields.extend([
            FieldDefinition::new("minimumSeeders", "Minimum Seeders", FieldType::Number, ValueKind::Integer, json!(1))
                .with_help_text("Minimum number of seeders required.")
                .advanced(),
            FieldDefinition::new("seedCriteria.seedRatio", "Seed Ratio", FieldType::Number, ValueKind::OptionalFloat, Value::Null)
                .with_help_text("The ratio a torrent should reach before stopping, empty uses the download client's default. Ratio should be at least 1.0 and follow the indexers rules"),
            FieldDefinition::new("seedCriteria.seedTime", "Seed Time", FieldType::Number, ValueKind::OptionalInteger, Value::Null)
                .with_unit("minutes")
                .with_help_text("The time a torrent should be seeded before stopping, empty uses the download client's default")
                .advanced(),
            FieldDefinition::new(
                "rejectBlocklistedTorrentHashesWhileGrabbing",
                "Reject Blocklisted Torrent Hashes While Grabbing",
                FieldType::Checkbox,
                ValueKind::Bool,
                json!(false),
            )
            .with_help_text("If a torrent is blocked by hash it may not properly be rejected during RSS/Search for some indexers, enabling this will allow it to be rejected after the torrent is grabbed, but before it is sent to the client.")
            .advanced(),
            FieldDefinition::new("requiredFlags", "Required Flags", FieldType::Select, ValueKind::IntegerList, json!([]))
                .with_help_text("Select which indexer flags should be mandatory. Leave blank to use with all flags.")
                .with_help_link("https://wiki.servarr.com/radarr/settings#indexer-flags")
                .with_select_options(
                    INDEXER_FLAGS
                        .iter()
                        .map(|(value, name)| SelectOption::new(*value, name))
                        .collect(),
                )
                .advanced(),
        ]);
    }
    fields
}

/// Lidarr's `NewznabSettings` and `TorznabSettings` fields (D177): no
/// languages or failing file types, an early download limit, and a
/// discography seed time. Its minimum seeders and discography seed time
/// are text boxes, as upstream declares them.
fn lidarr_fields(flavor: Flavor) -> Vec<FieldDefinition> {
    let mut fields = vec![
        FieldDefinition::new(
            "baseUrl",
            "URL",
            FieldType::Textbox,
            ValueKind::Text,
            Value::Null,
        ),
        FieldDefinition::new(
            "apiPath",
            "API Path",
            FieldType::Textbox,
            ValueKind::Text,
            json!("/api"),
        )
        .with_help_text("Path to the api, usually /api")
        .advanced(),
        FieldDefinition::new(
            "apiKey",
            "API Key",
            FieldType::Textbox,
            ValueKind::Text,
            Value::Null,
        )
        .with_privacy(Privacy::ApiKey),
        FieldDefinition::new(
            "categories",
            "Categories",
            FieldType::Select,
            ValueKind::IntegerList,
            json!([3000, 3010, 3030, 3040]),
        )
        .with_help_text("Drop down list; at least one category must be selected.")
        .with_options_action("newznabCategories"),
        FieldDefinition::new(
            "earlyReleaseLimit",
            "Early Download Limit",
            FieldType::Number,
            ValueKind::OptionalInteger,
            Value::Null,
        )
        .with_unit("days")
        .with_help_text(
            "Time before release date Denkeeper will download from this indexer, empty is no limit",
        )
        .advanced(),
        FieldDefinition::new(
            "additionalParameters",
            "Additional Parameters",
            FieldType::Textbox,
            ValueKind::Text,
            Value::Null,
        )
        .with_help_text("Additional Newznab parameters")
        .advanced(),
    ];
    if flavor == Flavor::Torznab {
        fields.extend([
            FieldDefinition::new("minimumSeeders", "Minimum Seeders", FieldType::Textbox, ValueKind::Integer, json!(1))
                .with_help_text("Minimum number of seeders required.")
                .advanced(),
            FieldDefinition::new("seedCriteria.seedRatio", "Seed Ratio", FieldType::Number, ValueKind::OptionalFloat, Value::Null)
                .with_help_text("The ratio a torrent should reach before stopping, empty uses the download client's default. Ratio should be at least 1.0 and follow the indexers rules"),
            FieldDefinition::new("seedCriteria.seedTime", "Seed Time", FieldType::Number, ValueKind::OptionalInteger, Value::Null)
                .with_unit("minutes")
                .with_help_text("The time a torrent should be seeded before stopping, empty uses the download client's default")
                .advanced(),
            FieldDefinition::new(
                "seedCriteria.discographySeedTime",
                "Discography Seed Time",
                FieldType::Textbox,
                ValueKind::OptionalInteger,
                Value::Null,
            )
            .with_unit("minutes")
            .with_help_text("The time a torrent should be seeded before stopping, empty is download client's default")
            .advanced(),
            FieldDefinition::new(
                "rejectBlocklistedTorrentHashesWhileGrabbing",
                "Reject Blocklisted Torrent Hashes While Grabbing",
                FieldType::Checkbox,
                ValueKind::Bool,
                json!(false),
            )
            .with_help_text("If a torrent is blocked by hash it may not properly be rejected during RSS/Search for some indexers, enabling this will allow it to be rejected after the torrent is grabbed, but before it is sent to the client.")
            .advanced(),
        ]);
    }
    fields
}

/// Radarr's `IndexerFlags`, names with `_` as a space, as its schema lists
/// an enum without `FieldOption`s.
const INDEXER_FLAGS: &[(i32, &str)] = &[
    (1, "G Freeleech"),
    (2, "G Halfleech"),
    (4, "G DoubleUpload"),
    (8, "PTP Golden"),
    (16, "PTP Approved"),
    (32, "G Internal"),
    (64, "AHD Internal"),
    (128, "G Scene"),
    (1024, "AHD UserRelease"),
    (2048, "Nuked"),
];

/// Radarr's `RealLanguageFieldConverter`: every language but Unknown and
/// Any, the special ones (negative ids) first, then by name, a divider
/// after Original.
#[must_use]
pub fn movie_language_options() -> Vec<SelectOption> {
    let mut languages: Vec<MovieLanguage> = MovieLanguage::ALL
        .iter()
        .copied()
        .filter(|language| *language != MovieLanguage::UNKNOWN && *language != MovieLanguage::ANY)
        .collect();
    languages.sort_by(|a, b| (a.id > 0).cmp(&(b.id > 0)).then(a.name.cmp(b.name)));
    languages
        .iter()
        .map(|language| SelectOption {
            value: language.id,
            name: language.name.to_owned(),
            order: 0,
            hint: None,
            divider_after: *language == MovieLanguage::ORIGINAL,
        })
        .collect()
}

/// Upstream's `RealLanguageFieldConverter`: every language but Unknown, the
/// special ones (negative ids) first, then by name.
fn language_options() -> Vec<SelectOption> {
    let mut languages: Vec<Language> = Language::ALL
        .iter()
        .copied()
        .filter(|language| *language != Language::UNKNOWN)
        .collect();
    languages.sort_by(|a, b| (a.id > 0).cmp(&(b.id > 0)).then(a.name.cmp(b.name)));
    languages
        .iter()
        .map(|language| SelectOption {
            value: language.id,
            name: language.name.to_owned(),
            order: 0,
            hint: None,
            divider_after: false,
        })
        .collect()
}

/// Upstream's `NewznabSettingsValidator` / `TorznabSettingsValidator` with
/// FluentValidation's messages; Radarr's for the movies, Lidarr's for the music.
pub(crate) fn validate(
    flavor: Flavor,
    library: Library,
    stored: &Map<String, Value>,
) -> Vec<SettingsFailure> {
    let mut failures = Vec::new();
    let text = |name: &str| stored.get(name).and_then(Value::as_str);
    let list_empty = |name: &str| {
        stored
            .get(name)
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    };
    if library != Library::Series {
        if list_empty("categories") {
            failures.push(SettingsFailure::new(
                "",
                "'Categories' must be provided".to_owned(),
                Value::Null,
                "",
            ));
        }
    } else if list_empty("categories") && list_empty("animeCategories") {
        failures.push(SettingsFailure::new(
            "",
            "Either 'Categories' or 'Anime Categories' must be provided".to_owned(),
            Value::Null,
            "",
        ));
    }
    let base_url = text("baseUrl");
    let base_value = stored.get("baseUrl").cloned().unwrap_or(Value::Null);
    if base_url.is_none_or(|url| url.trim().is_empty()) {
        failures.push(SettingsFailure::new(
            "BaseUrl",
            "'Base Url' must not be empty.".to_owned(),
            base_value.clone(),
            "NotEmptyValidator",
        ));
    }
    let valid_root = base_url.is_some_and(|url| {
        let lower = url.to_ascii_lowercase();
        lower.starts_with("http") && reqwest::Url::parse(url).is_ok()
    });
    if !valid_root {
        failures.push(SettingsFailure::new(
            "BaseUrl",
            "must be valid URL that starts with http(s)://".to_owned(),
            base_value,
            "PredicateValidator",
        ));
    }
    if let Some(path) = text("apiPath") {
        let lower = path.to_ascii_lowercase();
        let rest = lower.strip_prefix('/').unwrap_or(&lower);
        let host_follows = |after: &str| {
            after
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        let is_url = rest
            .strip_prefix("https://")
            .or_else(|| rest.strip_prefix("http://"))
            .is_some_and(host_follows);
        if is_url {
            failures.push(SettingsFailure::new(
                "ApiPath",
                "Must be a valid URL path (ie: '/api')".to_owned(),
                json!(path),
                "RegularExpressionValidator",
            ));
        }
    }
    let needs_key = flavor == Flavor::Newznab
        && base_url.is_some_and(|url| {
            let lower = url.to_lowercase();
            let hosts = match library {
                Library::Series => API_KEY_HOSTS,
                // Lidarr's list is Radarr's.
                Library::Movies | Library::Music => RADARR_API_KEY_HOSTS,
            };
            hosts.iter().any(|host| lower.contains(host))
        });
    if needs_key && text("apiKey").is_none_or(|key| key.trim().is_empty()) {
        failures.push(SettingsFailure::new(
            "ApiKey",
            "'Api Key' must not be empty.".to_owned(),
            stored.get("apiKey").cloned().unwrap_or(Value::Null),
            "NotEmptyValidator",
        ));
    }
    if let Some(parameters) = text("additionalParameters").filter(|text| !text.trim().is_empty())
        && !has_parameter_pair(parameters)
    {
        failures.push(SettingsFailure::new(
            "AdditionalParameters",
            "'Additional Parameters' is not in the correct format.".to_owned(),
            json!(parameters),
            "RegularExpressionValidator",
        ));
    }
    if flavor == Flavor::Torznab {
        for (name, property) in [
            ("seedCriteria.seedRatio", "SeedCriteria.SeedRatio"),
            ("seedCriteria.seedTime", "SeedCriteria.SeedTime"),
            (
                "seedCriteria.seasonPackSeedRatio",
                "SeedCriteria.SeasonPackSeedRatio",
            ),
            (
                "seedCriteria.seasonPackSeedTime",
                "SeedCriteria.SeasonPackSeedTime",
            ),
            (
                "seedCriteria.discographySeedTime",
                "SeedCriteria.DiscographySeedTime",
            ),
        ] {
            if let Some(value) = stored.get(name).and_then(Value::as_f64)
                && value <= 0.0
            {
                let mut failure = SettingsFailure::new(
                    property,
                    "Should be greater than zero".to_owned(),
                    json!(value),
                    "GreaterThanValidator",
                );
                failure.is_warning = true;
                failures.push(failure);
            }
        }
    }
    failures
}

/// Upstream's unanchored `(&.+?\=.+?)+`: an `&`, then at least one
/// character, `=`, at least one character.
fn has_parameter_pair(text: &str) -> bool {
    text.match_indices('&').any(|(start, _)| {
        let after = &text[start + 1..];
        after
            .char_indices()
            .skip(1)
            .any(|(index, c)| c == '=' && after[index + 1..].chars().next().is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(value: Value) -> Map<String, Value> {
        value.as_object().expect("an object").clone()
    }

    #[test]
    fn jackett_urls_validate() {
        let ok = stored(
            json!({"baseUrl": "http://localhost:9117/", "apiPath": "/api", "categories": [5000]}),
        );
        assert!(
            validate(Flavor::Torznab, Library::Series, &ok).is_empty(),
            "{:?}",
            validate(Flavor::Torznab, Library::Series, &ok)
        );
    }

    #[test]
    fn validator_matches_upstream() {
        let bad = stored(json!({
            "baseUrl": "localhost",
            "apiPath": "http://box/api",
            "categories": [],
            "animeCategories": [],
            "additionalParameters": "nothing",
            "seedCriteria.seedRatio": 0.0,
        }));
        let failures = validate(Flavor::Torznab, Library::Series, &bad);
        let names: Vec<&str> = failures.iter().map(|f| f.property_name.as_str()).collect();
        assert_eq!(
            names,
            [
                "",
                "BaseUrl",
                "ApiPath",
                "AdditionalParameters",
                "SeedCriteria.SeedRatio"
            ],
            "{failures:?}"
        );
        assert!(failures[4].is_warning, "seed goals only warn");

        let key = stored(json!({"baseUrl": "https://api.dognzb.cr", "categories": [5030]}));
        let failures = validate(Flavor::Newznab, Library::Series, &key);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert_eq!(failures[0].property_name, "ApiKey", "{failures:?}");
        assert!(
            validate(Flavor::Torznab, Library::Series, &key).is_empty(),
            "Torznab has no key list"
        );
    }

    #[test]
    fn additional_parameters_need_a_pair() {
        assert!(has_parameter_pair("&a=b"), "pair");
        assert!(has_parameter_pair("x&cat=1&y"), "anywhere");
        assert!(!has_parameter_pair("&=b"), "a name is needed");
        assert!(!has_parameter_pair("&a="), "a value is needed");
    }

    #[test]
    fn stored_values_read_with_defaults() {
        let settings =
            NewznabSettings::from_stored(Flavor::Torznab, &stored(json!({"baseUrl": "http://x"})))
                .expect("valid");
        assert_eq!(settings.api_path, "/api", "{settings:?}");
        assert_eq!(settings.categories, [5030, 5040], "{settings:?}");
        assert_eq!(
            settings.fail_downloads,
            [0, 1],
            "Torznab's default fail downloads"
        );
        assert_eq!(settings.minimum_seeders, 1, "{settings:?}");
    }

    #[test]
    fn the_grab_time_blocklist_check_is_read_in_every_library() {
        for library in [Library::Series, Library::Movies, Library::Music] {
            let off =
                NewznabSettings::from_stored_for(Flavor::Torznab, library, &stored(json!({})))
                    .expect("valid");
            assert!(
                !off.reject_blocklisted_torrent_hashes_while_grabbing,
                "{library:?}: off by default"
            );
            let on = NewznabSettings::from_stored_for(
                Flavor::Torznab,
                library,
                &stored(json!({"rejectBlocklistedTorrentHashesWhileGrabbing": true})),
            )
            .expect("valid");
            assert!(
                on.reject_blocklisted_torrent_hashes_while_grabbing,
                "{library:?}: the stored box is read"
            );
        }
    }

    #[test]
    fn the_grab_time_file_check_is_read_off_by_default() {
        let off = NewznabSettings::from_stored(Flavor::Torznab, &stored(json!({}))).expect("valid");
        assert!(
            !off.reject_torrent_files_with_blocked_extensions_while_grabbing,
            "upstream's default"
        );
        let on = NewznabSettings::from_stored(
            Flavor::Torznab,
            &stored(json!({"rejectTorrentFilesWithBlockedExtensionsWhileGrabbing": true})),
        )
        .expect("valid");
        assert!(
            on.reject_torrent_files_with_blocked_extensions_while_grabbing,
            "the stored box is read"
        );
    }
}
