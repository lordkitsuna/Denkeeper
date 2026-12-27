//! What the import reads from a Radarr database (D176), typed. Read by
//! column name with defaults for missing columns, as the Sonarr reader
//! (D35), whose helpers it shares: Radarr's encodings are Sonarr's
//! (`Datastore/Converters`), with Radarr's quality, language and
//! availability numbers.

use chrono::{DateTime, Utc};
use denkeeper_notifications::Event;
use denkeeper_organizer::ColonReplacement;
use denkeeper_organizer::movie_file_name_builder::MovieNamingConfig;
use denkeeper_profiles::movie_profiles::MovieProfileItem;
use serde_json::Value;

use crate::upstream_import::row_values::{
    date_time, flag, format_items, ids, int, json, optional_i64, optional_int, profile_items,
    terms, text,
};
use crate::upstream_import::sqlite_reader::{ReadError, Row, UpstreamDatabase};
use crate::upstream_import::upstream_model::{
    PROVIDER_COLUMNS, UpstreamAutoTag, UpstreamCustomFormat, UpstreamDelayProfile,
    UpstreamProvider, UpstreamQualityDefinition, UpstreamRemotePathMapping, UpstreamTag, provider,
};
use crate::upstream_import::upstream_tables::{
    count_not_imported, read_auto_tags, read_connections, read_custom_formats, read_delay_profiles,
    read_metadata_consumers, read_providers, read_quality_definitions, read_remote_path_mappings,
    read_tags, rows,
};

/// Everything the import uses, plus counts of what it doesn't bring over.
#[derive(Debug, Clone, Default)]
pub struct RadarrData {
    /// Upstream's migration number, when known.
    pub schema_version: Option<i64>,
    pub tags: Vec<UpstreamTag>,
    pub root_folders: Vec<String>,
    /// Radarr keeps the sizes on the definitions (MB per minute).
    pub quality_definitions: Vec<UpstreamQualityDefinition>,
    pub custom_formats: Vec<UpstreamCustomFormat>,
    pub quality_profiles: Vec<RadarrQualityProfile>,
    /// In Radarr's order (`Order`); its id 1 is the default.
    pub delay_profiles: Vec<UpstreamDelayProfile>,
    pub release_profiles: Vec<RadarrReleaseProfile>,
    /// Radarr's naming settings, when it has its row.
    pub naming: Option<MovieNamingConfig>,
    pub movies: Vec<RadarrMovie>,
    pub movie_files: Vec<RadarrMovieFile>,
    pub collections: Vec<RadarrCollection>,
    pub exclusions: Vec<RadarrExclusion>,
    pub indexers: Vec<UpstreamProvider>,
    pub download_clients: Vec<UpstreamProvider>,
    /// Connections (Radarr's `Notifications`), with Radarr's events.
    pub connections: Vec<UpstreamProvider>,
    pub remote_path_mappings: Vec<UpstreamRemotePathMapping>,
    pub import_lists: Vec<RadarrImportList>,
    /// Metadata consumers: the provider part (its `enable` too).
    pub metadata: Vec<UpstreamProvider>,
    pub auto_tags: Vec<UpstreamAutoTag>,
    /// Tables not imported (yet), with their row counts.
    pub not_imported: Vec<(&'static str, i64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RadarrQualityProfile {
    pub id: i32,
    pub name: String,
    pub upgrade_allowed: bool,
    /// A quality or group id.
    pub cutoff: i32,
    /// Radarr's stored items, read as Denkeeper stores them; `Err` when
    /// they can't be read.
    pub items: Result<Vec<MovieProfileItem>, String>,
    /// Radarr's language id (`-1` any, `-2` original).
    pub language: i32,
    /// Radarr custom format id and score.
    pub format_items: Vec<(i32, i32)>,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub min_upgrade_format_score: i32,
}

/// A movie with what Radarr knows of it (`Movies` and its
/// `MovieMetadata`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RadarrMovie {
    pub id: i32,
    pub tmdb_id: i32,
    pub imdb_id: Option<String>,
    pub title: String,
    pub year: Option<i32>,
    pub path: String,
    pub monitored: bool,
    pub quality_profile_id: i32,
    /// The API's name (`released`).
    pub minimum_availability: String,
    pub tags: Vec<i32>,
    pub added: Option<DateTime<Utc>>,
}

/// A movie file, with Radarr's quality and language ids.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RadarrMovieFile {
    pub id: i32,
    pub movie_id: i32,
    pub relative_path: Option<String>,
    /// Bytes.
    pub size: i64,
    pub date_added: Option<DateTime<Utc>>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    pub edition: Option<String>,
    pub original_file_path: Option<String>,
    pub indexer_flags: i32,
    pub quality_id: i32,
    pub revision_version: i32,
    pub revision_real: i32,
    pub revision_is_repack: bool,
    pub languages: Vec<i32>,
}

/// A collection's settings: what monitoring it adds movies with.
#[derive(Debug, Clone, PartialEq)]
pub struct RadarrCollection {
    pub tmdb_id: i32,
    pub title: String,
    pub overview: Option<String>,
    pub monitored: bool,
    pub quality_profile_id: i32,
    pub root_folder_path: String,
    pub minimum_availability: &'static str,
    pub search_on_add: bool,
    pub tags: Vec<i32>,
}

/// An import list: the provider part and its movie options, as the API
/// names them.
#[derive(Debug, Clone, PartialEq)]
pub struct RadarrImportList {
    pub provider: UpstreamProvider,
    pub enabled: bool,
    pub enable_auto: bool,
    /// `movieOnly`, `movieAndCollection` or `none`.
    pub monitor: &'static str,
    /// Radarr's id.
    pub quality_profile_id: i32,
    pub root_folder_path: String,
    pub search_on_add: bool,
    pub minimum_availability: &'static str,
}

/// An import list exclusion, by TMDB id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarrExclusion {
    pub tmdb_id: i32,
    pub title: String,
    pub year: i32,
}

/// Radarr's `MovieStatusType` as stored (a number, or a name in older
/// rows) to the API's names Denkeeper stores; `deleted` and unknown
/// ones become `released`, Radarr's default.
#[must_use]
pub fn minimum_availability(value: Option<&Value>) -> &'static str {
    let names = ["tba", "announced", "inCinemas", "released"];
    match value {
        Some(Value::Number(number)) => number
            .as_i64()
            .and_then(|number| usize::try_from(number).ok())
            .and_then(|index| names.get(index).copied())
            .unwrap_or("released"),
        Some(Value::String(text)) => names
            .into_iter()
            .find(|name| name.eq_ignore_ascii_case(text))
            .unwrap_or("released"),
        _ => "released",
    }
}

/// Radarr's release profile: one indexer (0 for any), no air date rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarrReleaseProfile {
    pub id: i32,
    pub name: Option<String>,
    pub enabled: bool,
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    pub indexer_id: i32,
    pub tags: Vec<i32>,
}

/// Tables the import doesn't bring over yet, and which of their rows do
/// something: named in the report with their counts. Built-in rows that
/// do nothing (metadata writers that are off, collections nobody
/// monitors) aren't counted.
const NOT_IMPORTED: &[(&str, &str)] = &[("History", "true"), ("Blocklist", "true")];

/// Reads everything the import uses.
pub async fn read_radarr(database: &UpstreamDatabase) -> Result<RadarrData, ReadError> {
    let schema_version = database.schema_version().await?;
    let tags = read_tags(database).await?;
    let root_folders = read_root_folders(database).await?;
    let quality_definitions = read_quality_definitions(database).await?;
    let custom_formats = read_custom_formats(database).await?;
    let quality_profiles = read_quality_profiles(database).await?;
    let delay_profiles = read_delay_profiles(database).await?;
    let release_profiles = read_release_profiles(database).await?;
    let naming = read_naming(database).await?;
    let movies = read_movies(database).await?;
    let movie_files = read_movie_files(database).await?;
    let collections = read_collections(database).await?;
    let exclusions = read_exclusions(database).await?;
    let indexers = read_providers(database, "Indexers", &PROVIDER_COLUMNS).await?;
    let download_clients = read_providers(database, "DownloadClients", &PROVIDER_COLUMNS).await?;
    let connections = read_connections(database, &PROVIDER_COLUMNS, &Event::MOVIES).await?;
    let remote_path_mappings = read_remote_path_mappings(database).await?;
    let import_lists = read_import_lists(database).await?;
    let metadata = read_metadata_consumers(database).await?;
    let auto_tags = read_auto_tags(database).await?;
    let not_imported = count_not_imported(database, NOT_IMPORTED).await?;
    Ok(RadarrData {
        schema_version,
        tags,
        root_folders,
        quality_definitions,
        custom_formats,
        quality_profiles,
        delay_profiles,
        release_profiles,
        naming,
        movies,
        movie_files,
        collections,
        exclusions,
        indexers,
        download_clients,
        connections,
        remote_path_mappings,
        import_lists,
        metadata,
        auto_tags,
        not_imported,
    })
}

/// The root folders' paths; blank ones are left out.
async fn read_root_folders(database: &UpstreamDatabase) -> Result<Vec<String>, ReadError> {
    let mut folders = Vec::new();
    for row in rows(database, "RootFolders", &["Id", "Path"]).await? {
        if let Some(path) = text(&row, "Path").filter(|path| !path.trim().is_empty()) {
            folders.push(path);
        }
    }
    Ok(folders)
}

async fn read_quality_profiles(
    database: &UpstreamDatabase,
) -> Result<Vec<RadarrQualityProfile>, ReadError> {
    let mut profiles = Vec::new();
    for row in rows(
        database,
        "QualityProfiles",
        &[
            "Id",
            "Name",
            "Cutoff",
            "Items",
            "Language",
            "UpgradeAllowed",
            "FormatItems",
            "MinFormatScore",
            "CutoffFormatScore",
            "MinUpgradeFormatScore",
        ],
    )
    .await?
    {
        profiles.push(RadarrQualityProfile {
            id: int(&row, "Id"),
            name: text(&row, "Name").unwrap_or_default(),
            upgrade_allowed: row.get("UpgradeAllowed").is_none_or(Value::is_null)
                || flag(&row, "UpgradeAllowed"),
            cutoff: int(&row, "Cutoff"),
            items: profile_items(&json(&row, "Items")),
            // Radarr's migration 177 default: English.
            language: optional_int(&row, "Language").unwrap_or(1),
            format_items: format_items(&json(&row, "FormatItems")),
            min_format_score: int(&row, "MinFormatScore"),
            cutoff_format_score: int(&row, "CutoffFormatScore"),
            // Radarr's migration 239 default.
            min_upgrade_format_score: optional_int(&row, "MinUpgradeFormatScore").unwrap_or(1),
        });
    }
    Ok(profiles)
}

async fn read_release_profiles(
    database: &UpstreamDatabase,
) -> Result<Vec<RadarrReleaseProfile>, ReadError> {
    let mut profiles = Vec::new();
    for row in rows(
        database,
        "ReleaseProfiles",
        &[
            "Id",
            "Name",
            "Enabled",
            "Required",
            "Ignored",
            "IndexerId",
            "Tags",
        ],
    )
    .await?
    {
        profiles.push(RadarrReleaseProfile {
            id: int(&row, "Id"),
            name: text(&row, "Name").filter(|name| !name.trim().is_empty()),
            enabled: row.get("Enabled").is_none_or(Value::is_null) || flag(&row, "Enabled"),
            required: terms(&json(&row, "Required")),
            ignored: terms(&json(&row, "Ignored")),
            indexer_id: optional_int(&row, "IndexerId").unwrap_or(0).max(0),
            tags: ids(&json(&row, "Tags")),
        });
    }
    Ok(profiles)
}

/// Radarr's naming row; a missing or blank format takes Denkeeper's
/// default.
async fn read_naming(database: &UpstreamDatabase) -> Result<Option<MovieNamingConfig>, ReadError> {
    Ok(rows(
        database,
        "NamingConfig",
        &[
            "Id",
            "RenameMovies",
            "ReplaceIllegalCharacters",
            "ColonReplacementFormat",
            "StandardMovieFormat",
            "MovieFolderFormat",
        ],
    )
    .await?
    .first()
    .map(|row| {
        let defaults = MovieNamingConfig::default();
        let format = |column: &str, default: &str| {
            text(row, column)
                .filter(|format| !format.trim().is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        MovieNamingConfig {
            rename_movies: flag(row, "RenameMovies"),
            replace_illegal_characters: optional_i64(row, "ReplaceIllegalCharacters")
                .is_none_or(|value| value != 0),
            colon_replacement: optional_i64(row, "ColonReplacementFormat")
                .and_then(ColonReplacement::from_number)
                .unwrap_or(defaults.colon_replacement),
            standard_movie_format: format("StandardMovieFormat", &defaults.standard_movie_format),
            movie_folder_format: format("MovieFolderFormat", &defaults.movie_folder_format),
        }
    }))
}

async fn read_movie_files(database: &UpstreamDatabase) -> Result<Vec<RadarrMovieFile>, ReadError> {
    let mut files = Vec::new();
    for row in rows(
        database,
        "MovieFiles",
        &[
            "Id",
            "MovieId",
            "Quality",
            "Size",
            "DateAdded",
            "SceneName",
            "ReleaseGroup",
            "RelativePath",
            "Edition",
            "Languages",
            "IndexerFlags",
            "OriginalFilePath",
        ],
    )
    .await?
    {
        files.push(movie_file(&row));
    }
    Ok(files)
}

/// The collections with a TMDB id.
async fn read_collections(database: &UpstreamDatabase) -> Result<Vec<RadarrCollection>, ReadError> {
    let mut collections = Vec::new();
    for row in rows(
        database,
        "Collections",
        &[
            "Id",
            "TmdbId",
            "Title",
            "Overview",
            "Monitored",
            "QualityProfileId",
            "RootFolderPath",
            "MinimumAvailability",
            "SearchOnAdd",
            "Tags",
        ],
    )
    .await?
    {
        let Some(tmdb_id) = optional_int(&row, "TmdbId").filter(|id| *id > 0) else {
            continue;
        };
        collections.push(RadarrCollection {
            tmdb_id,
            title: text(&row, "Title").unwrap_or_default(),
            overview: text(&row, "Overview").filter(|text| !text.is_empty()),
            monitored: flag(&row, "Monitored"),
            quality_profile_id: int(&row, "QualityProfileId"),
            root_folder_path: text(&row, "RootFolderPath").unwrap_or_default(),
            minimum_availability: minimum_availability(row.get("MinimumAvailability")),
            search_on_add: flag(&row, "SearchOnAdd"),
            tags: ids(&json(&row, "Tags")),
        });
    }
    Ok(collections)
}

async fn read_exclusions(database: &UpstreamDatabase) -> Result<Vec<RadarrExclusion>, ReadError> {
    let mut exclusions = Vec::new();
    for row in rows(
        database,
        "ImportExclusions",
        &["Id", "TmdbId", "MovieTitle", "MovieYear"],
    )
    .await?
    {
        exclusions.push(RadarrExclusion {
            tmdb_id: int(&row, "TmdbId"),
            title: text(&row, "MovieTitle").unwrap_or_default(),
            year: int(&row, "MovieYear"),
        });
    }
    Ok(exclusions)
}

async fn read_import_lists(
    database: &UpstreamDatabase,
) -> Result<Vec<RadarrImportList>, ReadError> {
    let mut lists = Vec::new();
    for row in rows(
        database,
        "ImportLists",
        &[
            "Id",
            "Name",
            "Implementation",
            "ConfigContract",
            "Settings",
            "Tags",
            "Enabled",
            "EnableAuto",
            "Monitor",
            "QualityProfileId",
            "RootFolderPath",
            "SearchOnAdd",
            "MinimumAvailability",
        ],
    )
    .await?
    {
        let monitor = ["movieOnly", "movieAndCollection", "none"];
        lists.push(RadarrImportList {
            provider: provider(&row),
            enabled: flag(&row, "Enabled"),
            enable_auto: flag(&row, "EnableAuto"),
            monitor: usize::try_from(optional_i64(&row, "Monitor").unwrap_or(0))
                .ok()
                .and_then(|index| monitor.get(index).copied())
                .unwrap_or("movieOnly"),
            quality_profile_id: int(&row, "QualityProfileId"),
            root_folder_path: text(&row, "RootFolderPath").unwrap_or_default(),
            search_on_add: flag(&row, "SearchOnAdd"),
            minimum_availability: minimum_availability(row.get("MinimumAvailability")),
        });
    }
    Ok(lists)
}

/// The movies with their metadata: `MovieMetadata` since Radarr's
/// migration 207, the `Movies` row's own columns before.
async fn read_movies(database: &UpstreamDatabase) -> Result<Vec<RadarrMovie>, ReadError> {
    let movie_columns = database.columns("Movies").await?;
    if movie_columns.is_empty() {
        return Ok(Vec::new());
    }
    let own = [
        "Id",
        "Path",
        "Monitored",
        "QualityProfileId",
        "MinimumAvailability",
        "Tags",
        "Added",
    ];
    let meta = ["TmdbId", "ImdbId", "Title", "Year"];
    let has_metadata = movie_columns
        .iter()
        .any(|column| column == "MovieMetadataId")
        && !database.columns("MovieMetadata").await?.is_empty();
    let found = if has_metadata {
        let select: Vec<String> = own
            .iter()
            .filter(|name| movie_columns.iter().any(|column| column == *name))
            .map(|name| format!("m.\"{name}\""))
            .chain(meta.iter().map(|name| format!("mm.\"{name}\"")))
            .collect();
        database
            .query(&format!(
                "SELECT {} FROM \"Movies\" m LEFT JOIN \"MovieMetadata\" mm \
                 ON mm.\"Id\" = m.\"MovieMetadataId\" ORDER BY m.\"Id\"",
                select.join(", ")
            ))
            .await?
    } else {
        let wanted: Vec<&str> = own.iter().chain(meta.iter()).copied().collect();
        rows(database, "Movies", &wanted).await?
    };
    Ok(found
        .iter()
        .map(|row| RadarrMovie {
            id: int(row, "Id"),
            tmdb_id: int(row, "TmdbId"),
            imdb_id: text(row, "ImdbId").filter(|id| !id.is_empty()),
            title: text(row, "Title").unwrap_or_default(),
            year: optional_int(row, "Year").filter(|year| *year > 0),
            path: text(row, "Path").unwrap_or_default(),
            monitored: flag(row, "Monitored"),
            quality_profile_id: int(row, "QualityProfileId"),
            minimum_availability: minimum_availability(row.get("MinimumAvailability")).to_owned(),
            tags: ids(&json(row, "Tags")),
            added: text(row, "Added").and_then(|date| date_time(&date)),
        })
        .collect())
}

fn movie_file(row: &Row) -> RadarrMovieFile {
    let quality = json(row, "Quality");
    let quality_id = quality
        .get("quality")
        .and_then(|value| value.as_i64().or_else(|| value.get("id")?.as_i64()))
        .and_then(|id| i32::try_from(id).ok())
        .unwrap_or(0);
    let revision = quality.get("revision");
    let revision_int = |name: &str, absent: i32| {
        revision
            .and_then(|revision| revision.get(name)?.as_i64())
            .and_then(|value| i32::try_from(value).ok())
            .unwrap_or(absent)
    };
    let present = |column: &str| text(row, column).filter(|value| !value.trim().is_empty());
    RadarrMovieFile {
        id: int(row, "Id"),
        movie_id: int(row, "MovieId"),
        relative_path: present("RelativePath"),
        size: optional_i64(row, "Size").unwrap_or(0),
        date_added: text(row, "DateAdded").and_then(|date| date_time(&date)),
        scene_name: present("SceneName"),
        release_group: present("ReleaseGroup"),
        edition: present("Edition"),
        original_file_path: present("OriginalFilePath"),
        indexer_flags: int(row, "IndexerFlags"),
        quality_id,
        revision_version: revision_int("version", 1),
        revision_real: revision_int("real", 0),
        revision_is_repack: revision
            .and_then(|revision| revision.get("isRepack")?.as_bool())
            .unwrap_or(false),
        languages: ids(&json(row, "Languages")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn availability_reads_radarrs_numbers_and_names() {
        let read = |value: Value| minimum_availability(Some(&value));
        assert_eq!(
            [json!(0), json!(1), json!(2), json!(3)].map(read),
            ["tba", "announced", "inCinemas", "released"]
        );
        assert_eq!(read(json!(-1)), "released", "deleted");
        assert_eq!(read(json!("InCinemas")), "inCinemas");
        assert_eq!(minimum_availability(None), "released");
    }
}
