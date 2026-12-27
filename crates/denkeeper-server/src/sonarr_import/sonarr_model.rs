//! What the import reads from a Sonarr database (D35), typed. Read by
//! column name with defaults for missing columns, so v4 and v5 both work.
//!
//! Sonarr's own encodings (`Datastore/Converters`): embedded documents are
//! camelCase JSON text with enums as camelCase strings (older rows may hold
//! numbers), qualities and languages as their ids, custom format
//! conditions as `{type, body}` pairs, dates as text.

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use denkeeper_notifications::Event;
use denkeeper_organizer::{ColonReplacement, MultiEpisodeStyle, NamingConfig};
use denkeeper_profiles::custom_format::StoredSpecification;
use serde_json::{Map, Value};

use super::sqlite_reader::{ReadError, Row, SonarrDatabase};

/// Everything the import uses, plus counts of what it doesn't bring over.
#[derive(Debug, Clone, Default)]
pub struct SonarrData {
    /// Upstream's migration number, when known.
    pub schema_version: Option<i64>,
    pub tags: Vec<SonarrTag>,
    pub root_folders: Vec<String>,
    pub quality_definitions: Vec<SonarrQualityDefinition>,
    pub custom_formats: Vec<SonarrCustomFormat>,
    pub quality_profiles: Vec<SonarrQualityProfile>,
    pub series: Vec<SonarrSeries>,
    pub episodes: Vec<SonarrEpisode>,
    pub episode_files: Vec<SonarrEpisodeFile>,
    pub indexers: Vec<SonarrProvider>,
    pub download_clients: Vec<SonarrProvider>,
    /// Connections (Sonarr's `Notifications` table).
    pub connections: Vec<SonarrProvider>,
    /// In Sonarr's order (`Order`); its id 1 is the default.
    pub delay_profiles: Vec<SonarrDelayProfile>,
    pub release_profiles: Vec<SonarrReleaseProfile>,
    pub remote_path_mappings: Vec<SonarrRemotePathMapping>,
    pub import_lists: Vec<SonarrImportList>,
    pub import_list_exclusions: Vec<SonarrExclusion>,
    /// The naming settings (D42), when Sonarr has its row.
    pub naming: Option<NamingConfig>,
    /// Tables Denkeeper has no counterpart for yet, with their row counts.
    pub not_imported: Vec<(&'static str, i64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonarrDelayProfile {
    pub id: i32,
    pub enable_usenet: bool,
    pub enable_torrent: bool,
    /// `usenet` or `torrent` (Sonarr stores 1 or 2).
    pub preferred_protocol: &'static str,
    pub usenet_delay: i32,
    pub torrent_delay: i32,
    pub bypass_if_highest_quality: bool,
    pub bypass_if_above_custom_format_score: bool,
    pub minimum_custom_format_score: i32,
    pub tags: Vec<i32>,
}

/// An import list (D45): the provider part and its series options, as
/// the API names them.
#[derive(Debug, Clone, PartialEq)]
pub struct SonarrImportList {
    pub provider: SonarrProvider,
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

/// A remote path mapping (D41), as Sonarr saved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonarrRemotePathMapping {
    pub host: String,
    pub remote_path: String,
    pub local_path: String,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonarrTag {
    pub id: i32,
    pub label: String,
}

/// Sizes in MB per minute, as upstream's.
#[derive(Debug, Clone, PartialEq)]
pub struct SonarrQualityDefinition {
    pub quality_id: i32,
    pub title: String,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SonarrCustomFormat {
    pub id: i32,
    pub name: String,
    pub include_when_renaming: bool,
    /// In Denkeeper's stored shape (`implementation`, `fields` by name).
    pub specifications: Vec<StoredSpecification>,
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

/// An indexer or download client: upstream's provider definition.
#[derive(Debug, Clone, PartialEq)]
pub struct SonarrProvider {
    pub id: i32,
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    /// Upstream's settings with nested objects flattened to the API's
    /// field names (`seedCriteria.seedRatio`); enums as Sonarr stored them.
    pub settings: Map<String, Value>,
    pub tags: Vec<i32>,
    pub priority: i32,
    /// Download clients.
    pub enable: bool,
    pub remove_completed_downloads: bool,
    pub remove_failed_downloads: bool,
    /// Indexers.
    pub enable_rss: bool,
    pub enable_automatic_search: bool,
    pub enable_interactive_search: bool,
    pub download_client_id: Option<i32>,
    pub season_search_maximum_single_episode_age: i32,
    /// Connections: the events whose `On…` column is set (`Grab`,
    /// `SeriesAdd`), and whether health warnings are sent too.
    pub events: Vec<String>,
    pub include_health_warnings: bool,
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
pub async fn read_sonarr(database: &SonarrDatabase) -> Result<SonarrData, ReadError> {
    let mut data = SonarrData {
        schema_version: database.schema_version().await?,
        ..SonarrData::default()
    };
    for row in rows(database, "Tags", &["Id", "Label"]).await? {
        data.tags.push(SonarrTag {
            id: int(&row, "Id"),
            label: text(&row, "Label").unwrap_or_default(),
        });
    }
    let mut delay_rows = rows(
        database,
        "DelayProfiles",
        &[
            "Id",
            "EnableUsenet",
            "EnableTorrent",
            "PreferredProtocol",
            "UsenetDelay",
            "TorrentDelay",
            "Order",
            "BypassIfHighestQuality",
            "BypassIfAboveCustomFormatScore",
            "MinimumCustomFormatScore",
            "Tags",
        ],
    )
    .await?;
    delay_rows.sort_by_key(|row| optional_int(row, "Order").unwrap_or(i32::MAX));
    for row in delay_rows {
        data.delay_profiles.push(SonarrDelayProfile {
            id: int(&row, "Id"),
            enable_usenet: flag(&row, "EnableUsenet"),
            enable_torrent: flag(&row, "EnableTorrent"),
            preferred_protocol: if int(&row, "PreferredProtocol") == 2 {
                "torrent"
            } else {
                "usenet"
            },
            usenet_delay: int(&row, "UsenetDelay").max(0),
            torrent_delay: int(&row, "TorrentDelay").max(0),
            bypass_if_highest_quality: flag(&row, "BypassIfHighestQuality"),
            bypass_if_above_custom_format_score: flag(&row, "BypassIfAboveCustomFormatScore"),
            minimum_custom_format_score: optional_int(&row, "MinimumCustomFormatScore")
                .unwrap_or(0),
            tags: ids(&json(&row, "Tags")),
        });
    }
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
        data.release_profiles.push(release_profile(&row));
    }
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
        data.import_lists.push(SonarrImportList {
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
    for row in rows(database, "ImportListExclusions", &["Id", "TvdbId", "Title"]).await? {
        data.import_list_exclusions.push(SonarrExclusion {
            tvdb_id: int(&row, "TvdbId"),
            title: text(&row, "Title").unwrap_or_default(),
        });
    }
    for row in rows(
        database,
        "RemotePathMappings",
        &["Id", "Host", "RemotePath", "LocalPath"],
    )
    .await?
    {
        data.remote_path_mappings.push(SonarrRemotePathMapping {
            host: text(&row, "Host").unwrap_or_default(),
            remote_path: text(&row, "RemotePath").unwrap_or_default(),
            local_path: text(&row, "LocalPath").unwrap_or_default(),
        });
    }
    data.naming = rows(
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
    .map(naming);
    for row in rows(database, "RootFolders", &["Id", "Path"]).await? {
        if let Some(path) = text(&row, "Path") {
            data.root_folders.push(path);
        }
    }
    for row in rows(
        database,
        "QualityDefinitions",
        &[
            "Id",
            "Quality",
            "Title",
            "MinSize",
            "MaxSize",
            "PreferredSize",
        ],
    )
    .await?
    {
        data.quality_definitions.push(SonarrQualityDefinition {
            quality_id: int(&row, "Quality"),
            title: text(&row, "Title").unwrap_or_default(),
            min_size: float(&row, "MinSize"),
            max_size: float(&row, "MaxSize"),
            preferred_size: float(&row, "PreferredSize"),
        });
    }
    // Sonarr v4 keeps size limits on the definitions; v5 moved them into
    // the profiles' items (upstream migration 207). Carry them the same way.
    let definition_sizes = database
        .columns("QualityDefinitions")
        .await?
        .iter()
        .any(|column| column == "MinSize")
        .then(|| {
            data.quality_definitions
                .iter()
                .map(|definition| (definition.quality_id, definition))
                .collect::<std::collections::HashMap<_, _>>()
        });
    for row in rows(
        database,
        "CustomFormats",
        &[
            "Id",
            "Name",
            "Specifications",
            "IncludeCustomFormatWhenRenaming",
        ],
    )
    .await?
    {
        data.custom_formats.push(SonarrCustomFormat {
            id: int(&row, "Id"),
            name: text(&row, "Name").unwrap_or_default(),
            include_when_renaming: flag(&row, "IncludeCustomFormatWhenRenaming"),
            specifications: specifications(&json(&row, "Specifications")),
        });
    }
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
        data.quality_profiles.push(SonarrQualityProfile {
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
    for row in rows(database, "Series", &SERIES_COLUMNS).await? {
        data.series.push(series(&row));
    }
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
        data.episodes.push(SonarrEpisode {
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
        data.episode_files.push(episode_file(&row));
    }
    for row in rows(database, "Indexers", &PROVIDER_COLUMNS).await? {
        data.indexers.push(provider(&row));
    }
    for row in rows(database, "DownloadClients", &PROVIDER_COLUMNS).await? {
        data.download_clients.push(provider(&row));
    }
    let connection_columns: Vec<String> = PROVIDER_COLUMNS
        .iter()
        .map(|column| (*column).to_owned())
        .chain(["IncludeHealthWarnings".to_owned()])
        .chain(Event::ALL.iter().map(|event| format!("On{}", event.name())))
        .collect();
    let connection_columns: Vec<&str> = connection_columns.iter().map(String::as_str).collect();
    for row in rows(database, "Notifications", &connection_columns).await? {
        let mut connection = provider(&row);
        connection.events = Event::ALL
            .iter()
            .map(|event| event.name())
            .filter(|name| flag(&row, &format!("On{name}")))
            .map(str::to_owned)
            .collect();
        connection.include_health_warnings = flag(&row, "IncludeHealthWarnings");
        data.connections.push(connection);
    }
    for (table, counts) in NOT_IMPORTED {
        if database.columns(table).await?.is_empty() {
            continue;
        }
        let count = database
            .query(&format!(
                "SELECT count(*) AS n FROM \"{table}\" WHERE {counts}"
            ))
            .await?
            .first()
            .and_then(|row| row.get("n"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if count > 0 {
            data.not_imported.push((table, count));
        }
    }
    Ok(data)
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

/// Every row of `table` by id, with only the `wanted` columns it has (a
/// v4 or v5 difference reads as missing); none when there's no such table.
///
/// Never `SELECT *`: Sonarr keeps large values the import doesn't use
/// (`EpisodeFiles.MediaInfo` runs to hundreds of kB a row), and the
/// `sqlite3` program's JSON output slows to minutes on them.
pub(crate) async fn rows(
    database: &SonarrDatabase,
    table: &str,
    wanted: &[&str],
) -> Result<Vec<Row>, ReadError> {
    let columns = database.columns(table).await?;
    let selected: Vec<String> = wanted
        .iter()
        .filter(|name| columns.iter().any(|column| column == *name))
        .map(|name| format!("\"{name}\""))
        .collect();
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    let order = if columns.iter().any(|column| column == "Id") {
        " ORDER BY \"Id\""
    } else {
        ""
    };
    database
        .query(&format!(
            "SELECT {} FROM \"{table}\"{order}",
            selected.join(", ")
        ))
        .await
}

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

pub(crate) fn provider(row: &Row) -> SonarrProvider {
    let mut settings = Map::new();
    if let Value::Object(stored) = json(row, "Settings") {
        flatten("", stored, &mut settings);
    }
    SonarrProvider {
        id: int(row, "Id"),
        name: text(row, "Name").unwrap_or_default(),
        implementation: text(row, "Implementation").unwrap_or_default(),
        config_contract: text(row, "ConfigContract").unwrap_or_default(),
        settings,
        tags: ids(&json(row, "Tags")),
        priority: optional_int(row, "Priority").unwrap_or(25),
        enable: row.get("Enable").is_none_or(Value::is_null) || flag(row, "Enable"),
        remove_completed_downloads: optional_int(row, "RemoveCompletedDownloads")
            .is_none_or(|v| v != 0),
        remove_failed_downloads: optional_int(row, "RemoveFailedDownloads").is_none_or(|v| v != 0),
        enable_rss: flag(row, "EnableRss"),
        enable_automatic_search: flag(row, "EnableAutomaticSearch"),
        enable_interactive_search: flag(row, "EnableInteractiveSearch"),
        download_client_id: optional_int(row, "DownloadClientId").filter(|id| *id > 0),
        season_search_maximum_single_episode_age: int(row, "SeasonSearchMaximumSingleEpisodeAge"),
        events: Vec::new(),
        include_health_warnings: false,
    }
}

/// Upstream's migration 207 (`ProfileUpdater207.SetSizes`): every item,
/// grouped ones too, takes its quality's definition sizes.
fn sizes_into_items(
    items: &mut Value,
    sizes: &std::collections::HashMap<i32, &SonarrQualityDefinition>,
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

/// Nested settings objects to the API's dotted field names; lists and
/// values stay as they are.
fn flatten(prefix: &str, object: Map<String, Value>, into: &mut Map<String, Value>) {
    for (key, value) in object {
        let name = if prefix.is_empty() {
            key
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            Value::Object(inner) => flatten(&name, inner, into),
            other => {
                into.insert(name, other);
            }
        }
    }
}

/// `{type, body}` conditions to Denkeeper's stored shape: the body's
/// `name`, `negate` and `required` become their own fields, the rest
/// `fields`.
pub(crate) fn specifications(stored: &Value) -> Vec<StoredSpecification> {
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|wrapper| {
            let implementation = wrapper.get("type")?.as_str()?.to_owned();
            let mut body = wrapper.get("body")?.as_object()?.clone();
            let name = body
                .remove("name")
                .and_then(|name| name.as_str().map(str::to_owned))
                .unwrap_or_default();
            let negate = body
                .remove("negate")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let required = body
                .remove("required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            Some(StoredSpecification {
                name,
                implementation,
                negate,
                required,
                fields: body,
            })
        })
        .collect()
}

pub(crate) fn format_items(stored: &Value) -> Vec<(i32, i32)> {
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let format = i32::try_from(item.get("format")?.as_i64()?).ok()?;
            let score = item
                .get("score")
                .and_then(Value::as_i64)
                .and_then(|score| i32::try_from(score).ok())
                .unwrap_or(0);
            Some((format, score))
        })
        .collect()
}

/// A JSON list of ids (`[1, 2]`), or `[{"id": 1}]`.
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

/// A JSON array of terms, blanks dropped.
pub(crate) fn terms(stored: &Value) -> Vec<String> {
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|term| !term.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn ids(stored: &Value) -> Vec<i32> {
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_i64().or_else(|| item.get("id")?.as_i64()))
        .filter_map(|id| i32::try_from(id).ok())
        .collect()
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

/// JSON stored as text; `Null` when absent or unreadable.
pub(crate) fn json(row: &Row, column: &str) -> Value {
    match row.get(column) {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or(Value::Null),
        Some(other) => other.clone(),
        None => Value::Null,
    }
}

pub(crate) fn text(row: &Row, column: &str) -> Option<String> {
    match row.get(column)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

pub(crate) fn optional_i64(row: &Row, column: &str) -> Option<i64> {
    match row.get(column)? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|f| f as i64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

pub(crate) fn optional_int(row: &Row, column: &str) -> Option<i32> {
    optional_i64(row, column).and_then(|value| i32::try_from(value).ok())
}

pub(crate) fn int(row: &Row, column: &str) -> i32 {
    optional_int(row, column).unwrap_or(0)
}

pub(crate) fn float(row: &Row, column: &str) -> Option<f64> {
    match row.get(column)? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// SQLite has no booleans: 0 or 1.
pub(crate) fn flag(row: &Row, column: &str) -> bool {
    optional_i64(row, column).is_some_and(|value| value != 0)
}

/// Sonarr's date-time text: `2024-01-02 03:04:05Z`, with or without
/// fractions, `T` or the `Z`; always UTC.
pub(crate) fn date_time(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(parsed) = DateTime::parse_from_rfc3339(text) {
        return Some(parsed.with_timezone(&Utc));
    }
    let bare = text.trim_end_matches('Z').replace('T', " ");
    NaiveDateTime::parse_from_str(&bare, "%Y-%m-%d %H:%M:%S%.f")
        .ok()
        .map(|naive| naive.and_utc())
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
    fn settings_flatten_to_field_names() {
        let mut flat = Map::new();
        let Value::Object(stored) = js!({
            "baseUrl": "http://jackett:9117/api/v2.0/indexers/all/results/torznab",
            "categories": [5030, 5040],
            "seedCriteria": {"seedRatio": 1.5, "seedTime": 60}
        }) else {
            unreachable!()
        };
        flatten("", stored, &mut flat);
        assert_eq!(flat["seedCriteria.seedRatio"], 1.5);
        assert_eq!(flat["seedCriteria.seedTime"], 60);
        assert_eq!(flat["categories"], js!([5030, 5040]));
        assert!(!flat.contains_key("seedCriteria"));
    }

    #[test]
    fn conditions_unwrap_to_the_stored_shape() {
        let stored = specifications(&js!([
            {"type": "ReleaseTitleSpecification",
             "body": {"name": "x265", "negate": true, "required": false, "value": "x265|HEVC"}},
            {"type": "SourceSpecification", "body": {"name": "Web", "value": 7}},
            {"broken": true}
        ]));
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].implementation, "ReleaseTitleSpecification");
        assert_eq!(stored[0].name, "x265");
        assert!(stored[0].negate);
        assert_eq!(
            stored[0].fields,
            js!({"value": "x265|HEVC"}).as_object().unwrap().clone()
        );
        assert_eq!(stored[0].to_specification().map(|_| ()), Ok(()));
        assert_eq!(stored[1].fields["value"], 7);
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
        let database = SonarrDatabase::open(&path, "sqlite3").await.unwrap();
        let data = read_sonarr(&database).await.unwrap();
        assert_eq!(data.schema_version, Some(214));
        assert_eq!(data.tags.len(), 2);
        assert_eq!(data.root_folders, ["/tv"]);
        assert_eq!(data.quality_definitions[1].min_size, Some(4.5));

        let format = &data.custom_formats[0];
        assert!(format.include_when_renaming);
        assert_eq!(format.specifications.len(), 2);
        assert!(format.specifications[0].required);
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
        assert!(kim.monitor_new_seasons && kim.season_folder);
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
        assert!(!piece.monitor_new_seasons);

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
        assert!(jackett.enable_rss && jackett.download_client_id.is_none());
        let transmission = &data.download_clients[0];
        assert_eq!(transmission.settings["olderTvPriority"], "first");
        assert!(transmission.remove_completed_downloads && !transmission.remove_failed_downloads);

        let discord = &data.connections[0];
        assert_eq!(discord.implementation, "Discord");
        assert_eq!(
            discord.events,
            ["Grab", "Download", "Upgrade", "HealthIssue"]
        );
        assert!(!discord.include_health_warnings);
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

    #[test]
    fn id_lists_take_both_shapes() {
        assert_eq!(ids(&js!([1, 2])), [1, 2]);
        assert_eq!(ids(&js!([{"id": 3}])), [3]);
        assert!(ids(&Value::Null).is_empty());
    }
}
