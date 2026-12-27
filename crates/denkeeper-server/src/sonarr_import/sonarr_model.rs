//! What the import reads from a Sonarr database (D35), typed. Read by
//! column name with defaults for missing columns, so v4 and v5 both work.
//!
//! Sonarr's own encodings (`Datastore/Converters`): embedded documents are
//! camelCase JSON text with enums as camelCase strings (older rows may hold
//! numbers), qualities and languages as their ids, custom format
//! conditions as `{type, body}` pairs, dates as text.

use chrono::{DateTime, NaiveDate, Utc};
use denkeeper_notifications::Event;
use denkeeper_organizer::{ColonReplacement, MultiEpisodeStyle, NamingConfig};
use serde_json::Value;

use crate::upstream_import::row_values::{
    date_time, flag, format_items, ids, int, json, optional_i64, optional_int, terms, text,
};
use crate::upstream_import::sqlite_reader::{ReadError, Row, UpstreamDatabase};
use crate::upstream_import::upstream_model::{
    UpstreamCustomFormat, UpstreamDelayProfile, UpstreamProvider, UpstreamQualityDefinition,
    UpstreamRemotePathMapping, UpstreamTag, provider,
};
use crate::upstream_import::upstream_tables::{
    count_not_imported, read_connections, read_custom_formats, read_delay_profiles, read_providers,
    read_quality_definitions, read_remote_path_mappings, read_tags, rows,
};

/// Everything the import uses, plus counts of what it doesn't bring over.
#[derive(Debug, Clone, Default)]
pub struct SonarrData {
    /// Upstream's migration number, when known.
    pub schema_version: Option<i64>,
    pub tags: Vec<UpstreamTag>,
    pub root_folders: Vec<String>,
    pub quality_definitions: Vec<UpstreamQualityDefinition>,
    pub custom_formats: Vec<UpstreamCustomFormat>,
    pub quality_profiles: Vec<SonarrQualityProfile>,
    pub series: Vec<SonarrSeries>,
    pub episodes: Vec<SonarrEpisode>,
    pub episode_files: Vec<SonarrEpisodeFile>,
    pub indexers: Vec<UpstreamProvider>,
    pub download_clients: Vec<UpstreamProvider>,
    /// Connections (Sonarr's `Notifications` table).
    pub connections: Vec<UpstreamProvider>,
    /// In Sonarr's order (`Order`); its id 1 is the default.
    pub delay_profiles: Vec<UpstreamDelayProfile>,
    pub release_profiles: Vec<SonarrReleaseProfile>,
    pub remote_path_mappings: Vec<UpstreamRemotePathMapping>,
    pub import_lists: Vec<SonarrImportList>,
    pub import_list_exclusions: Vec<SonarrExclusion>,
    /// The naming settings (D42), when Sonarr has its row.
    pub naming: Option<NamingConfig>,
    /// Tables Denkeeper has no counterpart for yet, with their row counts.
    pub not_imported: Vec<(&'static str, i64)>,
}

/// An import list (D45): the provider part and its series options, as
/// the API names them.
#[derive(Debug, Clone, PartialEq)]
pub struct SonarrImportList {
    pub provider: UpstreamProvider,
    pub enable_automatic_add: bool,
    pub search_for_missing_episodes: bool,
    pub should_monitor: &'static str,
    pub monitor_new_items: &'static str,
    /// Sonarr's id.
    pub quality_profile_id: i32,
    pub series_type: &'static str,
    pub season_folder: bool,
    pub root_folder_path: String,
}

/// Upstream's `MonitorTypes` numbers.
const MONITOR_TYPES: [&str; 14] = [
    "unknown",
    "all",
    "future",
    "missing",
    "existing",
    "firstSeason",
    "lastSeason",
    "latestSeason",
    "pilot",
    "recent",
    "monitorSpecials",
    "unmonitorSpecials",
    "none",
    "skip",
];

/// An import list exclusion (D46): Sonarr keys them by TVDB id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonarrExclusion {
    pub tvdb_id: i32,
    pub title: String,
}

/// A release profile (D40). Sonarr ids for tags and indexers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonarrReleaseProfile {
    pub id: i32,
    pub name: Option<String>,
    pub enabled: bool,
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    pub air_date_restriction: bool,
    pub air_date_grace_period: i32,
    pub allow_season_pack_without_all_episodes_aired: bool,
    pub indexer_ids: Vec<i32>,
    pub tags: Vec<i32>,
    pub excluded_tags: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SonarrQualityProfile {
    pub id: i32,
    pub name: String,
    pub upgrade_allowed: bool,
    /// A quality or group id.
    pub cutoff: i32,
    /// Upstream's stored item list, which `denkeeper_profiles::ProfileItem`
    /// reads as is.
    pub items: Value,
    /// Sonarr custom format id and score.
    pub format_items: Vec<(i32, i32)>,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub min_upgrade_format_score: i32,
}

/// Upstream's `SeriesTypes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SonarrSeriesType {
    Standard,
    Daily,
    Anime,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SonarrSeries {
    pub id: i32,
    pub tvdb_id: Option<i32>,
    pub tmdb_id: Option<i32>,
    pub imdb_id: Option<String>,
    pub title: String,
    pub year: Option<i32>,
    pub path: String,
    pub monitored: bool,
    /// Upstream's `MonitorNewItems`: `All` (true) or `None`.
    pub monitor_new_seasons: bool,
    pub season_folder: bool,
    pub series_type: SonarrSeriesType,
    pub quality_profile_id: Option<i32>,
    pub tags: Vec<i32>,
    /// Season number and whether it's monitored.
    pub seasons: Vec<(i32, bool)>,
    pub added: Option<DateTime<Utc>>,
}

/// TVDB-numbered, as Sonarr's episodes are.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SonarrEpisode {
    pub id: i32,
    pub series_id: i32,
    pub season_number: i32,
    pub episode_number: i32,
    pub absolute_number: Option<i32>,
    pub title: Option<String>,
    pub air_date: Option<NaiveDate>,
    pub monitored: bool,
    pub episode_file_id: Option<i32>,
    pub tvdb_id: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SonarrEpisodeFile {
    pub id: i32,
    pub series_id: i32,
    pub season_number: i32,
    pub relative_path: Option<String>,
    /// Bytes.
    pub size: i64,
    pub date_added: Option<DateTime<Utc>>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    pub quality_id: i32,
    pub revision_version: i32,
    pub revision_real: i32,
    pub revision_is_repack: bool,
    pub languages: Vec<i32>,
    /// Where the file came from. Absent from a series staged before it
    /// was read (D194), as the next two.
    #[serde(default)]
    pub original_file_path: Option<String>,
    /// Sonarr's `ReleaseType` as Denkeeper stores it: `unknown`,
    /// `singleEpisode`, `multiEpisode`, `seasonPack` or `multiSeasonPack`.
    #[serde(default = "unknown_release_type")]
    pub release_type: String,
    /// Sonarr's `IndexerFlags` bits.
    #[serde(default)]
    pub indexer_flags: i32,
}

fn unknown_release_type() -> String {
    "unknown".to_owned()
}

/// Tables with no counterpart yet, and which of their rows do something:
/// named in the report with their counts. Sonarr's built-in rows that do
/// nothing (the default delay profile without delays, metadata writers
/// that are off) aren't counted.
const NOT_IMPORTED: &[(&str, &str)] = &[
    ("AutoTagging", "true"),
    ("Metadata", "\"Enable\" = 1"),
    ("History", "true"),
    ("Blocklist", "true"),
];

/// Reads everything the import uses.
pub async fn read_sonarr(database: &UpstreamDatabase) -> Result<SonarrData, ReadError> {
    let schema_version = database.schema_version().await?;
    let tags = read_tags(database).await?;
    let delay_profiles = read_delay_profiles(database).await?;
    let release_profiles = read_release_profiles(database).await?;
    let import_lists = read_import_lists(database).await?;
    let import_list_exclusions = read_exclusions(database).await?;
    let remote_path_mappings = read_remote_path_mappings(database).await?;
    let naming = read_naming(database).await?;
    let root_folders = read_root_folders(database).await?;
    let quality_definitions = read_quality_definitions(database).await?;
    // Sonarr v4 keeps size limits on the definitions; v5 moved them into
    // the profiles' items (upstream migration 207). Carry them the same way.
    let sizes_on_definitions = database
        .columns("QualityDefinitions")
        .await?
        .iter()
        .any(|column| column == "MinSize");
    let custom_formats = read_custom_formats(database).await?;
    let quality_profiles = read_quality_profiles(
        database,
        sizes_on_definitions.then_some(quality_definitions.as_slice()),
    )
    .await?;
    let series = read_series(database).await?;
    let episodes = read_episodes(database).await?;
    let episode_files = read_episode_files(database).await?;
    let indexers = read_providers(database, "Indexers", &PROVIDER_COLUMNS).await?;
    let download_clients = read_providers(database, "DownloadClients", &PROVIDER_COLUMNS).await?;
    let connections = read_connections(database, &PROVIDER_COLUMNS, &Event::ALL).await?;
    let not_imported = count_not_imported(database, NOT_IMPORTED).await?;
    Ok(SonarrData {
        schema_version,
        tags,
        root_folders,
        quality_definitions,
        custom_formats,
        quality_profiles,
        series,
        episodes,
        episode_files,
        indexers,
        download_clients,
        connections,
        delay_profiles,
        release_profiles,
        remote_path_mappings,
        import_lists,
        import_list_exclusions,
        naming,
        not_imported,
    })
}

async fn read_release_profiles(
    database: &UpstreamDatabase,
) -> Result<Vec<SonarrReleaseProfile>, ReadError> {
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
            "AirDateRestriction",
            "AirDateGracePeriod",
            "AllowSeasonPackWithoutAllEpisodesAired",
            "IndexerId",
            "IndexerIds",
            "Tags",
            "ExcludedTags",
        ],
    )
    .await?
    {
        profiles.push(release_profile(&row));
    }
    Ok(profiles)
}

async fn read_import_lists(
    database: &UpstreamDatabase,
) -> Result<Vec<SonarrImportList>, ReadError> {
    let mut lists = Vec::new();
    for row in rows(
        database,
        "ImportLists",
        &[
            "Id",
            "Name",
            "Implementation",
            "Settings",
            "ConfigContract",
            "EnableAutomaticAdd",
            "RootFolderPath",
            "ShouldMonitor",
            "QualityProfileId",
            "Tags",
            "SeriesType",
            "SeasonFolder",
            "SearchForMissingEpisodes",
            "MonitorNewItems",
        ],
    )
    .await?
    {
        let number = |column: &str| optional_i64(&row, column).unwrap_or(0);
        lists.push(SonarrImportList {
            provider: provider(&row),
            enable_automatic_add: flag(&row, "EnableAutomaticAdd"),
            search_for_missing_episodes: optional_i64(&row, "SearchForMissingEpisodes")
                .is_none_or(|value| value != 0),
            should_monitor: usize::try_from(number("ShouldMonitor"))
                .ok()
                .and_then(|index| MONITOR_TYPES.get(index).copied())
                .unwrap_or("all"),
            monitor_new_items: if number("MonitorNewItems") == 1 {
                "none"
            } else {
                "all"
            },
            quality_profile_id: int(&row, "QualityProfileId"),
            series_type: match number("SeriesType") {
                1 => "daily",
                2 => "anime",
                _ => "standard",
            },
            season_folder: flag(&row, "SeasonFolder"),
            root_folder_path: text(&row, "RootFolderPath").unwrap_or_default(),
        });
    }
    Ok(lists)
}

async fn read_exclusions(database: &UpstreamDatabase) -> Result<Vec<SonarrExclusion>, ReadError> {
    let mut exclusions = Vec::new();
    for row in rows(database, "ImportListExclusions", &["Id", "TvdbId", "Title"]).await? {
        exclusions.push(SonarrExclusion {
            tvdb_id: int(&row, "TvdbId"),
            title: text(&row, "Title").unwrap_or_default(),
        });
    }
    Ok(exclusions)
}

async fn read_naming(database: &UpstreamDatabase) -> Result<Option<NamingConfig>, ReadError> {
    Ok(rows(
        database,
        "NamingConfig",
        &[
            "Id",
            "MultiEpisodeStyle",
            "RenameEpisodes",
            "StandardEpisodeFormat",
            "DailyEpisodeFormat",
            "SeasonFolderFormat",
            "SeriesFolderFormat",
            "AnimeEpisodeFormat",
            "ReplaceIllegalCharacters",
            "SpecialsFolderFormat",
            "ColonReplacementFormat",
            "CustomColonReplacementFormat",
        ],
    )
    .await?
    .first()
    .map(naming))
}

async fn read_root_folders(database: &UpstreamDatabase) -> Result<Vec<String>, ReadError> {
    let mut folders = Vec::new();
    for row in rows(database, "RootFolders", &["Id", "Path"]).await? {
        if let Some(path) = text(&row, "Path") {
            folders.push(path);
        }
    }
    Ok(folders)
}

/// The quality profiles; `definitions` are the quality definitions whose
/// sizes go onto the items (Sonarr v4's).
async fn read_quality_profiles(
    database: &UpstreamDatabase,
    definitions: Option<&[UpstreamQualityDefinition]>,
) -> Result<Vec<SonarrQualityProfile>, ReadError> {
    let definition_sizes = definitions.map(|definitions| {
        definitions
            .iter()
            .map(|definition| (definition.quality_id, definition))
            .collect::<std::collections::HashMap<_, _>>()
    });
    let mut profiles = Vec::new();
    for row in rows(
        database,
        "QualityProfiles",
        &[
            "Id",
            "Name",
            "Cutoff",
            "Items",
            "UpgradeAllowed",
            "FormatItems",
            "MinFormatScore",
            "CutoffFormatScore",
            "MinUpgradeFormatScore",
        ],
    )
    .await?
    {
        profiles.push(SonarrQualityProfile {
            id: int(&row, "Id"),
            name: text(&row, "Name").unwrap_or_default(),
            // Upstream's default when the column is NULL (an old row).
            upgrade_allowed: row.get("UpgradeAllowed").is_none_or(Value::is_null)
                || flag(&row, "UpgradeAllowed"),
            cutoff: int(&row, "Cutoff"),
            items: {
                let mut items = json(&row, "Items");
                if let Some(sizes) = &definition_sizes {
                    sizes_into_items(&mut items, sizes);
                }
                items
            },
            format_items: format_items(&json(&row, "FormatItems")),
            min_format_score: int(&row, "MinFormatScore"),
            cutoff_format_score: int(&row, "CutoffFormatScore"),
            min_upgrade_format_score: optional_int(&row, "MinUpgradeFormatScore").unwrap_or(1),
        });
    }
    Ok(profiles)
}

async fn read_series(database: &UpstreamDatabase) -> Result<Vec<SonarrSeries>, ReadError> {
    let mut found = Vec::new();
    for row in rows(database, "Series", &SERIES_COLUMNS).await? {
        found.push(series(&row));
    }
    Ok(found)
}

async fn read_episodes(database: &UpstreamDatabase) -> Result<Vec<SonarrEpisode>, ReadError> {
    let mut episodes = Vec::new();
    for row in rows(
        database,
        "Episodes",
        &[
            "Id",
            "SeriesId",
            "SeasonNumber",
            "EpisodeNumber",
            "AbsoluteEpisodeNumber",
            "Title",
            "AirDate",
            "Monitored",
            "EpisodeFileId",
            "TvdbId",
        ],
    )
    .await?
    {
        episodes.push(SonarrEpisode {
            id: int(&row, "Id"),
            series_id: int(&row, "SeriesId"),
            season_number: int(&row, "SeasonNumber"),
            episode_number: int(&row, "EpisodeNumber"),
            absolute_number: optional_int(&row, "AbsoluteEpisodeNumber"),
            title: text(&row, "Title"),
            air_date: text(&row, "AirDate").and_then(|date| date_only(&date)),
            monitored: flag(&row, "Monitored"),
            episode_file_id: optional_int(&row, "EpisodeFileId").filter(|id| *id > 0),
            tvdb_id: optional_int(&row, "TvdbId").filter(|id| *id > 0),
        });
    }
    Ok(episodes)
}

async fn read_episode_files(
    database: &UpstreamDatabase,
) -> Result<Vec<SonarrEpisodeFile>, ReadError> {
    let mut files = Vec::new();
    for row in rows(
        database,
        "EpisodeFiles",
        &[
            "Id",
            "SeriesId",
            "SeasonNumber",
            "RelativePath",
            "Size",
            "DateAdded",
            "SceneName",
            "ReleaseGroup",
            "Quality",
            "Languages",
            "OriginalFilePath",
            "ReleaseType",
            "IndexerFlags",
        ],
    )
    .await?
    {
        files.push(episode_file(&row));
    }
    Ok(files)
}

const SERIES_COLUMNS: [&str; 15] = [
    "Id",
    "TvdbId",
    "TmdbId",
    "ImdbId",
    "Title",
    "Year",
    "Path",
    "Monitored",
    "MonitorNewItems",
    "SeasonFolder",
    "SeriesType",
    "QualityProfileId",
    "Tags",
    "Seasons",
    "Added",
];

const PROVIDER_COLUMNS: [&str; 15] = [
    "Id",
    "Name",
    "Implementation",
    "ConfigContract",
    "Settings",
    "Tags",
    "Priority",
    "Enable",
    "RemoveCompletedDownloads",
    "RemoveFailedDownloads",
    "EnableRss",
    "EnableAutomaticSearch",
    "EnableInteractiveSearch",
    "DownloadClientId",
    "SeasonSearchMaximumSingleEpisodeAge",
];

fn series(row: &Row) -> SonarrSeries {
    SonarrSeries {
        id: int(row, "Id"),
        tvdb_id: optional_int(row, "TvdbId").filter(|id| *id > 0),
        tmdb_id: optional_int(row, "TmdbId").filter(|id| *id > 0),
        imdb_id: text(row, "ImdbId").filter(|id| !id.is_empty()),
        title: text(row, "Title").unwrap_or_default(),
        year: optional_int(row, "Year").filter(|year| *year > 0),
        path: text(row, "Path").unwrap_or_default(),
        monitored: flag(row, "Monitored"),
        monitor_new_seasons: enum_text(row.get("MonitorNewItems"), &["all", "none"])
            .is_none_or(|kind| kind == "all"),
        season_folder: flag(row, "SeasonFolder"),
        series_type: match enum_text(row.get("SeriesType"), &["standard", "daily", "anime"])
            .as_deref()
        {
            Some("daily") => SonarrSeriesType::Daily,
            Some("anime") => SonarrSeriesType::Anime,
            _ => SonarrSeriesType::Standard,
        },
        quality_profile_id: optional_int(row, "QualityProfileId").filter(|id| *id > 0),
        tags: ids(&json(row, "Tags")),
        seasons: json(row, "Seasons")
            .as_array()
            .map(|seasons| {
                seasons
                    .iter()
                    .filter_map(|season| {
                        let number = season.get("seasonNumber")?.as_i64()?;
                        let monitored = season
                            .get("monitored")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        Some((i32::try_from(number).ok()?, monitored))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        added: text(row, "Added").and_then(|date| date_time(&date)),
    }
}

fn episode_file(row: &Row) -> SonarrEpisodeFile {
    let quality = json(row, "Quality");
    // `QualityIntConverter`: the quality is its id; an object (`{"id": n}`)
    // is read too.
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
    SonarrEpisodeFile {
        id: int(row, "Id"),
        series_id: int(row, "SeriesId"),
        season_number: int(row, "SeasonNumber"),
        relative_path: text(row, "RelativePath").filter(|path| !path.is_empty()),
        size: optional_i64(row, "Size").unwrap_or(0),
        date_added: text(row, "DateAdded").and_then(|date| date_time(&date)),
        scene_name: text(row, "SceneName").filter(|name| !name.is_empty()),
        release_group: text(row, "ReleaseGroup").filter(|group| !group.is_empty()),
        quality_id,
        revision_version: revision_int("version", 1),
        revision_real: revision_int("real", 0),
        revision_is_repack: revision
            .and_then(|revision| revision.get("isRepack")?.as_bool())
            .unwrap_or(false),
        languages: ids(&json(row, "Languages")),
        original_file_path: text(row, "OriginalFilePath").filter(|path| !path.is_empty()),
        // Upstream's `ReleaseType` enum, stored as its number.
        release_type: match optional_int(row, "ReleaseType") {
            Some(1) => "singleEpisode",
            Some(2) => "multiEpisode",
            Some(3) => "seasonPack",
            Some(4) => "multiSeasonPack",
            _ => "unknown",
        }
        .to_owned(),
        indexer_flags: optional_int(row, "IndexerFlags").unwrap_or(0),
    }
}

/// Upstream's migration 207 (`ProfileUpdater207.SetSizes`): every item,
/// grouped ones too, takes its quality's definition sizes.
fn sizes_into_items(
    items: &mut Value,
    sizes: &std::collections::HashMap<i32, &UpstreamQualityDefinition>,
) {
    let Some(items) = items.as_array_mut() else {
        return;
    };
    for item in items {
        let quality = item
            .get("quality")
            .and_then(Value::as_i64)
            .and_then(|id| i32::try_from(id).ok());
        if let (Some(quality), Some(object)) = (quality, item.as_object_mut())
            && let Some(definition) = sizes.get(&quality)
        {
            object.insert("minSize".to_owned(), definition.min_size.into());
            object.insert("maxSize".to_owned(), definition.max_size.into());
            object.insert("preferredSize".to_owned(), definition.preferred_size.into());
        }
        if let Some(grouped) = item.get_mut("items") {
            sizes_into_items(grouped, sizes);
        }
    }
}

/// Sonarr's naming row; a missing column takes upstream's default.
fn naming(row: &Row) -> NamingConfig {
    let defaults = NamingConfig::default();
    let format =
        |column: &str, default: &str| text(row, column).unwrap_or_else(|| default.to_owned());
    NamingConfig {
        rename_episodes: flag(row, "RenameEpisodes"),
        replace_illegal_characters: optional_i64(row, "ReplaceIllegalCharacters")
            .is_none_or(|value| value != 0),
        colon_replacement: optional_i64(row, "ColonReplacementFormat")
            .and_then(ColonReplacement::from_number)
            .unwrap_or_default(),
        custom_colon_replacement: text(row, "CustomColonReplacementFormat").unwrap_or_default(),
        multi_episode_style: optional_i64(row, "MultiEpisodeStyle")
            .and_then(MultiEpisodeStyle::from_number)
            .unwrap_or_default(),
        standard_episode_format: format("StandardEpisodeFormat", &defaults.standard_episode_format),
        daily_episode_format: format("DailyEpisodeFormat", &defaults.daily_episode_format),
        anime_episode_format: format("AnimeEpisodeFormat", &defaults.anime_episode_format),
        series_folder_format: format("SeriesFolderFormat", &defaults.series_folder_format),
        season_folder_format: format("SeasonFolderFormat", &defaults.season_folder_format),
        specials_folder_format: format("SpecialsFolderFormat", &defaults.specials_folder_format),
    }
}

fn release_profile(row: &Row) -> SonarrReleaseProfile {
    // Before Sonarr's migration 224 a profile had one indexer (0: any).
    let indexer_ids = if row.contains_key("IndexerIds") {
        ids(&json(row, "IndexerIds"))
    } else {
        optional_int(row, "IndexerId")
            .filter(|id| *id > 0)
            .into_iter()
            .collect()
    };
    SonarrReleaseProfile {
        id: int(row, "Id"),
        name: text(row, "Name").filter(|name| !name.trim().is_empty()),
        enabled: flag(row, "Enabled"),
        required: terms(&json(row, "Required")),
        ignored: terms(&json(row, "Ignored")),
        air_date_restriction: flag(row, "AirDateRestriction"),
        air_date_grace_period: int(row, "AirDateGracePeriod"),
        allow_season_pack_without_all_episodes_aired: flag(
            row,
            "AllowSeasonPackWithoutAllEpisodesAired",
        ),
        indexer_ids,
        tags: ids(&json(row, "Tags")),
        excluded_tags: ids(&json(row, "ExcludedTags")),
    }
}

/// An enum column or setting: a number (its index in `names`) or a name,
/// in any letter case.
pub(crate) fn enum_text(value: Option<&Value>, names: &[&str]) -> Option<String> {
    match value? {
        Value::Number(number) => names
            .get(usize::try_from(number.as_i64()?).ok()?)
            .map(|name| (*name).to_owned()),
        Value::String(name) => Some(name.to_ascii_lowercase()),
        _ => None,
    }
}

/// An air date (`2024-01-02`), or the date of a date-time.
fn date_only(text: &str) -> Option<NaiveDate> {
    let text = text.trim();
    NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json as js;

    #[test]
    fn dates_read_in_sonarrs_forms() {
        let expected = "2024-01-02T03:04:05Z".parse::<DateTime<Utc>>().unwrap();
        for text in [
            "2024-01-02 03:04:05Z",
            "2024-01-02 03:04:05",
            "2024-01-02T03:04:05Z",
            "2024-01-02 03:04:05.0000000Z",
        ] {
            assert_eq!(date_time(text), Some(expected), "{text}");
        }
        assert_eq!(date_only("2024-01-02"), NaiveDate::from_ymd_opt(2024, 1, 2));
        assert_eq!(
            date_only("2024-01-02 00:00:00Z"),
            NaiveDate::from_ymd_opt(2024, 1, 2)
        );
        assert_eq!(date_only(""), None);
    }

    #[test]
    fn enums_read_as_numbers_or_names() {
        let names = ["standard", "daily", "anime"];
        assert_eq!(enum_text(Some(&js!(2)), &names).as_deref(), Some("anime"));
        assert_eq!(
            enum_text(Some(&js!("Daily")), &names).as_deref(),
            Some("daily")
        );
        assert_eq!(enum_text(Some(&js!(9)), &names), None);
        assert_eq!(enum_text(None, &names), None);
    }

    #[tokio::test]
    async fn a_sonarr_v4_database_reads_typed() {
        let folder = tempfile::tempdir().unwrap();
        let Some(path) = crate::sonarr_import::test_fixture::sonarr_database(folder.path(), "")
        else {
            return;
        };
        let database = UpstreamDatabase::open(&path, "sqlite3").await.unwrap();
        let data = read_sonarr(&database).await.unwrap();
        assert_eq!(data.schema_version, Some(214));
        assert_eq!(data.tags.len(), 2);
        assert_eq!(data.root_folders, ["/tv"]);
        assert_eq!(data.quality_definitions[1].min_size, Some(4.5));

        let format = &data.custom_formats[0];
        assert!(
            format.include_when_renaming,
            "the format's rename flag is read"
        );
        assert_eq!(format.specifications.len(), 2);
        assert!(
            format.specifications[0].required,
            "a specification's required flag is read"
        );
        for specification in &format.specifications {
            assert_eq!(specification.to_specification().map(|_| ()), Ok(()));
        }

        let profile = &data.quality_profiles[0];
        assert_eq!((profile.cutoff, profile.cutoff_format_score), (1000, 50));
        assert_eq!(profile.format_items, [(1, -100)]);
        let items: Vec<denkeeper_profiles::ProfileItem> =
            serde_json::from_value(profile.items.clone()).unwrap();
        assert_eq!(items.len(), 3, "Sonarr's items read as ours");
        assert_eq!(items[1].name.as_deref(), Some("WEB 1080p"));
        // v4's definition sizes moved onto the items, grouped ones too.
        assert_eq!(
            (
                items[0].min_size,
                items[0].max_size,
                items[0].preferred_size
            ),
            (Some(2.0), Some(100.0), Some(95.0))
        );
        assert_eq!(items[1].items[0].min_size, Some(4.5));
        assert_eq!(
            items[2].min_size, None,
            "Bluray-1080p has no definition here"
        );

        let kim = &data.series[0];
        assert_eq!((kim.tvdb_id, kim.tmdb_id), (Some(77808), Some(2045)));
        assert_eq!(kim.imdb_id.as_deref(), Some("tt0279600"));
        assert_eq!(kim.seasons, [(0, false), (1, true)]);
        assert_eq!(kim.tags, [2]);
        assert!(
            kim.monitor_new_seasons && kim.season_folder,
            "the series' new-season monitoring and season folders are read"
        );
        assert_eq!(kim.series_type, SonarrSeriesType::Standard);
        assert_eq!(
            kim.added.map(|added| added.to_rfc3339()).as_deref(),
            Some("2023-04-05T06:07:08+00:00")
        );
        let piece = &data.series[1];
        assert_eq!(
            (piece.tmdb_id, piece.series_type),
            (None, SonarrSeriesType::Anime)
        );
        assert!(
            !piece.monitor_new_seasons,
            "a series that doesn't monitor new seasons reads so"
        );

        assert_eq!(data.episodes.len(), 4);
        assert_eq!(data.episodes[1].title.as_deref(), Some("Bueller's Day Off"));
        assert_eq!(data.episodes[1].episode_file_id, Some(1));
        assert_eq!(data.episodes[2].episode_file_id, None, "0 means no file");
        assert_eq!(data.episodes[3].absolute_number, Some(1));

        let file = &data.episode_files[0];
        assert_eq!(
            (
                file.quality_id,
                file.revision_version,
                file.revision_is_repack
            ),
            (3, 2, true)
        );
        assert_eq!(file.languages, [1]);
        assert_eq!(file.size, 734_003_200);
        assert_eq!(
            (
                file.original_file_path.as_deref(),
                file.release_type.as_str(),
                file.indexer_flags,
                file.date_added.map(|added| added.to_rfc3339()).as_deref(),
            ),
            (
                Some("Kim.Possible.S01E01E02.1080p.WEB-DL-GRP/kp.mkv"),
                "multiEpisode",
                9,
                Some("2023-04-05T06:10:00+00:00")
            )
        );

        let jackett = &data.indexers[0];
        assert_eq!(jackett.implementation, "Torznab");
        assert_eq!(jackett.settings["seedCriteria.seedRatio"], 1.5);
        assert!(
            jackett.enable_rss && jackett.download_client_id.is_none(),
            "the indexer's RSS flag is read and its missing client stays none"
        );
        let transmission = &data.download_clients[0];
        assert_eq!(transmission.settings["olderTvPriority"], "first");
        assert!(
            transmission.remove_completed_downloads && !transmission.remove_failed_downloads,
            "the client's two removal flags are read apart"
        );

        let discord = &data.connections[0];
        assert_eq!(discord.implementation, "Discord");
        assert_eq!(
            discord.events,
            ["Grab", "Download", "Upgrade", "HealthIssue"]
        );
        assert!(
            !discord.include_health_warnings,
            "the connection's health warnings flag is read"
        );
        assert_eq!(discord.settings["grabFields"], js!([0, 1, 2]));

        let delays: Vec<(i32, i32, &str, Vec<i32>)> = data
            .delay_profiles
            .iter()
            .map(|p| (p.id, p.torrent_delay, p.preferred_protocol, p.tags.clone()))
            .collect();
        assert_eq!(
            delays,
            [(2, 0, "usenet", vec![]), (1, 120, "usenet", vec![])]
        );

        assert!(data.not_imported.is_empty(), "{:?}", data.not_imported);
    }
}
