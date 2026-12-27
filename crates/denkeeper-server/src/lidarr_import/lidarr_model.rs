//! What the import reads from a Lidarr database (D177, 19l), typed. Read
//! by column name with defaults for missing columns, as the Sonarr and
//! Radarr readers (D35, D176), whose helpers it shares: Lidarr's
//! encodings are theirs (`Datastore/Converters`), with Lidarr's quality
//! numbers, album types and monitoring options.

use chrono::{DateTime, Utc};
use denkeeper_notifications::Event;
use denkeeper_organizer::ColonReplacement;
use denkeeper_organizer::track_file_name_builder::MusicNamingConfig;
use denkeeper_profiles::music_profiles::{
    AlbumKind, MetadataItem, MusicProfileItem, PRIMARY_ALBUM_TYPES, RELEASE_STATUSES,
    SECONDARY_ALBUM_TYPES,
};
use serde_json::Value;

use crate::upstream_import::row_values::{
    date_time, flag, float, format_items, ids, int, json, optional_i64, optional_int,
    profile_items, specifications, terms, text,
};
use crate::upstream_import::sqlite_reader::{ReadError, Row, UpstreamDatabase};
use crate::upstream_import::upstream_model::{
    PROVIDER_COLUMNS, UpstreamAutoTag, UpstreamCustomFormat, UpstreamDelayProfile,
    UpstreamProvider, UpstreamQualityDefinition, UpstreamRemotePathMapping, UpstreamTag, provider,
};
use crate::upstream_import::upstream_tables::rows;

/// Everything the import uses, plus counts of what it doesn't bring over.
#[derive(Debug, Clone, Default)]
pub struct LidarrData {
    /// Upstream's migration number, when known.
    pub schema_version: Option<i64>,
    pub tags: Vec<UpstreamTag>,
    pub root_folders: Vec<LidarrRootFolder>,
    /// Sizes in kilobits a second, as Denkeeper keeps them.
    pub quality_definitions: Vec<UpstreamQualityDefinition>,
    pub custom_formats: Vec<UpstreamCustomFormat>,
    pub quality_profiles: Vec<LidarrQualityProfile>,
    pub metadata_profiles: Vec<LidarrMetadataProfile>,
    /// In Lidarr's order (`Order`); the default (its id 1) last.
    pub delay_profiles: Vec<UpstreamDelayProfile>,
    pub release_profiles: Vec<LidarrReleaseProfile>,
    /// Lidarr's naming settings, when it has its row.
    pub naming: Option<MusicNamingConfig>,
    pub artists: Vec<LidarrArtist>,
    pub albums: Vec<LidarrAlbum>,
    pub track_files: Vec<LidarrTrackFile>,
    pub exclusions: Vec<LidarrExclusion>,
    pub indexers: Vec<UpstreamProvider>,
    pub download_clients: Vec<UpstreamProvider>,
    /// With Lidarr's events (`On…` columns) by their names.
    pub connections: Vec<UpstreamProvider>,
    pub remote_path_mappings: Vec<UpstreamRemotePathMapping>,
    pub import_lists: Vec<LidarrImportList>,
    /// Metadata consumers, `enable` as Lidarr's.
    pub metadata: Vec<UpstreamProvider>,
    /// Lidarr's rules (its table's shape is Radarr's).
    pub auto_tags: Vec<UpstreamAutoTag>,
    /// Tables not imported (yet), with their row counts.
    pub not_imported: Vec<(&'static str, i64)>,
}

/// A root folder with Lidarr's add defaults; profile and tag ids are
/// Lidarr's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LidarrRootFolder {
    pub path: String,
    pub name: String,
    pub default_metadata_profile_id: i32,
    pub default_quality_profile_id: i32,
    /// API v1's `MonitorTypes` name.
    pub default_monitor_option: &'static str,
    /// API v1's `NewItemMonitorTypes` name.
    pub default_new_item_monitor_option: &'static str,
    pub default_tags: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LidarrQualityProfile {
    pub id: i32,
    pub name: String,
    pub upgrade_allowed: bool,
    /// A quality or group id.
    pub cutoff: i32,
    /// Lidarr's stored items (Radarr's shape); `Err` when they can't be
    /// read.
    pub items: Result<Vec<MusicProfileItem>, String>,
    /// Lidarr custom format id and score.
    pub format_items: Vec<(i32, i32)>,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
}

/// A metadata profile; `Err` lists that can't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LidarrMetadataProfile {
    pub id: i32,
    pub name: String,
    pub primary_album_types: Result<Vec<MetadataItem>, String>,
    pub secondary_album_types: Result<Vec<MetadataItem>, String>,
    pub release_statuses: Result<Vec<MetadataItem>, String>,
}

/// An artist with what Lidarr knows of it (`Artists` and its
/// `ArtistMetadata`); profile and tag ids are Lidarr's.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LidarrArtist {
    pub id: i32,
    pub artist_metadata_id: i32,
    pub foreign_artist_id: String,
    pub name: String,
    pub path: String,
    pub monitored: bool,
    /// API v1's `NewItemMonitorTypes` name.
    pub monitor_new_items: String,
    pub quality_profile_id: i32,
    pub metadata_profile_id: i32,
    pub tags: Vec<i32>,
    pub added: Option<DateTime<Utc>>,
}

/// An album's monitoring as Lidarr has it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LidarrAlbum {
    pub id: i32,
    pub artist_metadata_id: i32,
    pub foreign_album_id: String,
    pub title: String,
    pub monitored: bool,
    pub any_release_ok: bool,
    /// The MusicBrainz id of the release Lidarr monitors.
    pub monitored_release: Option<String>,
}

/// A track file with the MusicBrainz ids of the tracks it holds.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LidarrTrackFile {
    pub id: i32,
    /// Lidarr's album id.
    pub album_id: i32,
    pub path: String,
    /// Bytes.
    pub size: i64,
    pub modified: Option<DateTime<Utc>>,
    pub date_added: Option<DateTime<Utc>>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    pub original_file_path: Option<String>,
    pub indexer_flags: i32,
    pub quality_id: i32,
    pub revision_version: i32,
    pub revision_real: i32,
    pub revision_is_repack: bool,
    /// Lidarr's `MediaInfoModel`, as stored (an object, else `{}`).
    pub media_info: Value,
    pub foreign_track_ids: Vec<String>,
}

/// An import list exclusion, by MusicBrainz id (an artist's or an
/// album's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LidarrExclusion {
    pub foreign_id: String,
    pub name: String,
}

/// An import list with what Lidarr adds from it; profile and tag ids
/// are Lidarr's.
#[derive(Debug, Clone, PartialEq)]
pub struct LidarrImportList {
    pub provider: UpstreamProvider,
    pub enable_automatic_add: bool,
    /// API v1's `ImportListMonitorType` name.
    pub should_monitor: &'static str,
    pub should_monitor_existing: bool,
    pub should_search: bool,
    pub root_folder_path: String,
    /// API v1's `NewItemMonitorTypes` name.
    pub monitor_new_items: &'static str,
    pub quality_profile_id: i32,
    pub metadata_profile_id: i32,
}

/// Lidarr's release profile: no name, one indexer (0 for any).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LidarrReleaseProfile {
    pub id: i32,
    pub enabled: bool,
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    pub indexer_id: i32,
    pub tags: Vec<i32>,
}

/// Lidarr's `MonitorTypes` as stored (a number) to the API's name;
/// unknown ones are `all`, the API's default.
#[must_use]
pub fn monitor_option(value: Option<i64>) -> &'static str {
    let names = [
        "all", "future", "missing", "existing", "latest", "first", "none", "unknown",
    ];
    value
        .and_then(|number| usize::try_from(number).ok())
        .and_then(|index| names.get(index).copied())
        .unwrap_or("all")
}

/// Lidarr's `NewItemMonitorTypes` as stored to the API's name.
#[must_use]
pub fn new_item_monitor_option(value: Option<i64>) -> &'static str {
    match value {
        Some(1) => "none",
        Some(2) => "new",
        _ => "all",
    }
}

/// A metadata profile list as Lidarr stores it (`[{"primaryAlbumType":
/// 0, "allowed": true}]`; its converters write numbers and read names
/// too): `key` names the entry's type.
fn metadata_items(
    stored: &Value,
    key: &str,
    kinds: &[AlbumKind],
) -> Result<Vec<MetadataItem>, String> {
    let entries = stored
        .as_array()
        .ok_or_else(|| "it isn't a list".to_owned())?;
    entries
        .iter()
        .map(|entry| {
            let value = entry
                .get(key)
                .or_else(|| {
                    // Older or hand-written rows may capitalize.
                    let mut upper = key.chars();
                    let first = upper.next()?.to_ascii_uppercase();
                    entry.get(format!("{first}{}", upper.as_str()))
                })
                .ok_or_else(|| format!("an entry has no {key}"))?;
            let id = match value {
                Value::Number(number) => number.as_i64().and_then(|id| i32::try_from(id).ok()),
                Value::String(name) => kinds
                    .iter()
                    .find(|kind| kind.name.eq_ignore_ascii_case(name))
                    .map(|kind| kind.id),
                _ => None,
            }
            .filter(|id| kinds.iter().any(|kind| kind.id == *id))
            .ok_or_else(|| format!("{value} isn't one of Lidarr's"))?;
            let allowed = entry
                .get("allowed")
                .or_else(|| entry.get("Allowed"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(MetadataItem { id, allowed })
        })
        .collect()
}

/// Lidarr's `DelayProfileProtocolItem`s (since its migration 43): the
/// first is the preferred protocol.
fn delay_profile(row: &Row) -> UpstreamDelayProfile {
    let items = json(row, "Items");
    let items = items.as_array().cloned().unwrap_or_default();
    let item = |protocol: &str| {
        items.iter().find(|item| {
            item.get("protocol")
                .and_then(Value::as_str)
                .is_some_and(|name| name == protocol)
        })
    };
    let allowed = |protocol| {
        item(protocol).is_some_and(|item| item.get("allowed") == Some(&Value::Bool(true)))
    };
    let delay = |protocol| {
        item(protocol)
            .and_then(|item| item.get("delay"))
            .and_then(Value::as_i64)
            .and_then(|delay| i32::try_from(delay).ok())
            .unwrap_or(0)
            .max(0)
    };
    let torrent_first = items
        .first()
        .and_then(|item| item.get("protocol"))
        .and_then(Value::as_str)
        == Some("TorrentDownloadProtocol");
    UpstreamDelayProfile {
        id: int(row, "Id"),
        enable_usenet: allowed("UsenetDownloadProtocol"),
        enable_torrent: allowed("TorrentDownloadProtocol"),
        preferred_protocol: if torrent_first { "torrent" } else { "usenet" },
        usenet_delay: delay("UsenetDownloadProtocol"),
        torrent_delay: delay("TorrentDownloadProtocol"),
        bypass_if_highest_quality: flag(row, "BypassIfHighestQuality"),
        bypass_if_above_custom_format_score: flag(row, "BypassIfAboveCustomFormatScore"),
        minimum_custom_format_score: optional_int(row, "MinimumCustomFormatScore").unwrap_or(0),
        tags: ids(&json(row, "Tags")),
    }
}

/// Tables the import doesn't bring over (yet), and which of their rows
/// do something: named in the report with their counts.
const NOT_IMPORTED: &[(&str, &str)] = &[("History", "true"), ("Blocklist", "true")];

/// Reads everything the import uses.
pub async fn read_lidarr(database: &UpstreamDatabase) -> Result<LidarrData, ReadError> {
    let mut data = LidarrData {
        schema_version: database.schema_version().await?,
        ..LidarrData::default()
    };
    for row in rows(database, "Tags", &["Id", "Label"]).await? {
        data.tags.push(UpstreamTag {
            id: int(&row, "Id"),
            label: text(&row, "Label").unwrap_or_default(),
        });
    }
    for row in rows(
        database,
        "RootFolders",
        &[
            "Id",
            "Path",
            "Name",
            "DefaultMetadataProfileId",
            "DefaultQualityProfileId",
            "DefaultMonitorOption",
            "DefaultNewItemMonitorOption",
            "DefaultTags",
        ],
    )
    .await?
    {
        let Some(path) = text(&row, "Path").filter(|path| !path.trim().is_empty()) else {
            continue;
        };
        data.root_folders.push(LidarrRootFolder {
            path,
            name: text(&row, "Name").unwrap_or_default(),
            default_metadata_profile_id: int(&row, "DefaultMetadataProfileId"),
            default_quality_profile_id: int(&row, "DefaultQualityProfileId"),
            default_monitor_option: monitor_option(optional_i64(&row, "DefaultMonitorOption")),
            default_new_item_monitor_option: new_item_monitor_option(optional_i64(
                &row,
                "DefaultNewItemMonitorOption",
            )),
            default_tags: ids(&json(&row, "DefaultTags")),
        });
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
        data.quality_definitions.push(UpstreamQualityDefinition {
            quality_id: int(&row, "Quality"),
            title: text(&row, "Title").unwrap_or_default(),
            min_size: float(&row, "MinSize"),
            max_size: float(&row, "MaxSize"),
            preferred_size: float(&row, "PreferredSize"),
        });
    }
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
        data.custom_formats.push(UpstreamCustomFormat {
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
        ],
    )
    .await?
    {
        data.quality_profiles.push(LidarrQualityProfile {
            id: int(&row, "Id"),
            name: text(&row, "Name").unwrap_or_default(),
            upgrade_allowed: row.get("UpgradeAllowed").is_none_or(Value::is_null)
                || flag(&row, "UpgradeAllowed"),
            cutoff: int(&row, "Cutoff"),
            items: profile_items(&json(&row, "Items")),
            format_items: format_items(&json(&row, "FormatItems")),
            min_format_score: int(&row, "MinFormatScore"),
            cutoff_format_score: int(&row, "CutoffFormatScore"),
        });
    }
    for row in rows(
        database,
        "MetadataProfiles",
        &[
            "Id",
            "Name",
            "PrimaryAlbumTypes",
            "SecondaryAlbumTypes",
            "ReleaseStatuses",
        ],
    )
    .await?
    {
        data.metadata_profiles.push(LidarrMetadataProfile {
            id: int(&row, "Id"),
            name: text(&row, "Name").unwrap_or_default(),
            primary_album_types: metadata_items(
                &json(&row, "PrimaryAlbumTypes"),
                "primaryAlbumType",
                &PRIMARY_ALBUM_TYPES,
            ),
            secondary_album_types: metadata_items(
                &json(&row, "SecondaryAlbumTypes"),
                "secondaryAlbumType",
                &SECONDARY_ALBUM_TYPES,
            ),
            release_statuses: metadata_items(
                &json(&row, "ReleaseStatuses"),
                "releaseStatus",
                &RELEASE_STATUSES,
            ),
        });
    }
    let mut delay_rows = rows(
        database,
        "DelayProfiles",
        &[
            "Id",
            "Order",
            "Items",
            "BypassIfHighestQuality",
            "BypassIfAboveCustomFormatScore",
            "MinimumCustomFormatScore",
            "Tags",
        ],
    )
    .await?;
    delay_rows.sort_by_key(|row| optional_int(row, "Order").unwrap_or(i32::MAX));
    data.delay_profiles = delay_rows.iter().map(delay_profile).collect();
    for row in rows(
        database,
        "ReleaseProfiles",
        &["Id", "Enabled", "Required", "Ignored", "IndexerId", "Tags"],
    )
    .await?
    {
        data.release_profiles.push(LidarrReleaseProfile {
            id: int(&row, "Id"),
            enabled: row.get("Enabled").is_none_or(Value::is_null) || flag(&row, "Enabled"),
            required: terms(&json(&row, "Required")),
            ignored: terms(&json(&row, "Ignored")),
            indexer_id: optional_int(&row, "IndexerId").unwrap_or(0).max(0),
            tags: ids(&json(&row, "Tags")),
        });
    }
    data.naming = rows(
        database,
        "NamingConfig",
        &[
            "Id",
            "RenameTracks",
            "ReplaceIllegalCharacters",
            "ColonReplacementFormat",
            "StandardTrackFormat",
            "MultiDiscTrackFormat",
            "ArtistFolderFormat",
        ],
    )
    .await?
    .first()
    .map(|row| {
        let defaults = MusicNamingConfig::default();
        let format = |column: &str, default: &str| {
            text(row, column)
                .filter(|format| !format.trim().is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        MusicNamingConfig {
            rename_tracks: flag(row, "RenameTracks"),
            replace_illegal_characters: optional_i64(row, "ReplaceIllegalCharacters")
                .is_none_or(|value| value != 0),
            // Lidarr has no custom replacement.
            colon_replacement: optional_i64(row, "ColonReplacementFormat")
                .and_then(ColonReplacement::from_number)
                .filter(|colon| *colon != ColonReplacement::Custom)
                .unwrap_or(defaults.colon_replacement),
            standard_track_format: format("StandardTrackFormat", &defaults.standard_track_format),
            multi_disc_track_format: format(
                "MultiDiscTrackFormat",
                &defaults.multi_disc_track_format,
            ),
            artist_folder_format: format("ArtistFolderFormat", &defaults.artist_folder_format),
        }
    });
    read_library(database, &mut data).await?;
    read_providers(database, &mut data).await?;
    for row in rows(
        database,
        "ImportListExclusions",
        &["Id", "ForeignId", "Name"],
    )
    .await?
    {
        if let Some(foreign_id) = text(&row, "ForeignId").filter(|id| !id.trim().is_empty()) {
            data.exclusions.push(LidarrExclusion {
                foreign_id,
                name: text(&row, "Name").unwrap_or_default(),
            });
        }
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

/// Indexers, download clients, connections, remote path mappings,
/// import lists, metadata consumers and auto tagging rules.
async fn read_providers(
    database: &UpstreamDatabase,
    data: &mut LidarrData,
) -> Result<(), ReadError> {
    for row in rows(database, "Indexers", &PROVIDER_COLUMNS).await? {
        data.indexers.push(provider(&row));
    }
    for row in rows(database, "DownloadClients", &PROVIDER_COLUMNS).await? {
        data.download_clients.push(provider(&row));
    }
    let event_columns: Vec<String> = Event::MUSIC
        .iter()
        .map(|event| format!("On{}", event.name()))
        .collect();
    let connection_columns: Vec<&str> = PROVIDER_COLUMNS
        .iter()
        .copied()
        .chain(["IncludeHealthWarnings"])
        .chain(event_columns.iter().map(String::as_str))
        .collect();
    for row in rows(database, "Notifications", &connection_columns).await? {
        let mut connection = provider(&row);
        connection.events = Event::MUSIC
            .iter()
            .map(|event| event.name())
            .filter(|name| flag(&row, &format!("On{name}")))
            .map(str::to_owned)
            .collect();
        connection.include_health_warnings = flag(&row, "IncludeHealthWarnings");
        data.connections.push(connection);
    }
    for row in rows(
        database,
        "RemotePathMappings",
        &["Id", "Host", "RemotePath", "LocalPath"],
    )
    .await?
    {
        data.remote_path_mappings.push(UpstreamRemotePathMapping {
            host: text(&row, "Host").unwrap_or_default(),
            remote_path: text(&row, "RemotePath").unwrap_or_default(),
            local_path: text(&row, "LocalPath").unwrap_or_default(),
        });
    }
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
            "EnableAutomaticAdd",
            "ShouldMonitor",
            "ShouldMonitorExisting",
            "ShouldSearch",
            "RootFolderPath",
            "MonitorNewItems",
            "ProfileId",
            "MetadataProfileId",
        ],
    )
    .await?
    {
        // Lidarr's `ImportListMonitorType`.
        let monitor = ["none", "specificAlbum", "entireArtist"];
        data.import_lists.push(LidarrImportList {
            provider: provider(&row),
            enable_automatic_add: flag(&row, "EnableAutomaticAdd"),
            should_monitor: usize::try_from(optional_i64(&row, "ShouldMonitor").unwrap_or(2))
                .ok()
                .and_then(|index| monitor.get(index).copied())
                .unwrap_or("entireArtist"),
            should_monitor_existing: flag(&row, "ShouldMonitorExisting"),
            should_search: flag(&row, "ShouldSearch"),
            root_folder_path: text(&row, "RootFolderPath").unwrap_or_default(),
            monitor_new_items: new_item_monitor_option(optional_i64(&row, "MonitorNewItems")),
            quality_profile_id: int(&row, "ProfileId"),
            metadata_profile_id: int(&row, "MetadataProfileId"),
        });
    }
    for row in rows(
        database,
        "Metadata",
        &[
            "Id",
            "Enable",
            "Name",
            "Implementation",
            "Settings",
            "ConfigContract",
        ],
    )
    .await?
    {
        let mut consumer = provider(&row);
        consumer.enable = flag(&row, "Enable");
        data.metadata.push(consumer);
    }
    for row in rows(
        database,
        "AutoTagging",
        &[
            "Id",
            "Name",
            "Specifications",
            "RemoveTagsAutomatically",
            "Tags",
        ],
    )
    .await?
    {
        data.auto_tags.push(UpstreamAutoTag {
            name: text(&row, "Name").unwrap_or_default(),
            remove_tags_automatically: flag(&row, "RemoveTagsAutomatically"),
            tags: ids(&json(&row, "Tags")),
            conditions: specifications(&json(&row, "Specifications")),
        });
    }
    Ok(())
}

/// The artists, their albums' monitoring and their track files.
async fn read_library(database: &UpstreamDatabase, data: &mut LidarrData) -> Result<(), ReadError> {
    let tables = [
        "Artists",
        "ArtistMetadata",
        "Albums",
        "AlbumReleases",
        "Tracks",
        "TrackFiles",
    ];
    for table in tables {
        if database.columns(table).await?.is_empty() {
            return Ok(());
        }
    }
    for row in database
        .query(
            "SELECT a.\"Id\", a.\"ArtistMetadataId\", m.\"ForeignArtistId\", m.\"Name\", \
             a.\"Path\", a.\"Monitored\", a.\"MonitorNewItems\", a.\"QualityProfileId\", \
             a.\"MetadataProfileId\", a.\"Tags\", a.\"Added\" \
             FROM \"Artists\" a JOIN \"ArtistMetadata\" m ON m.\"Id\" = a.\"ArtistMetadataId\" \
             ORDER BY a.\"Id\"",
        )
        .await?
    {
        data.artists.push(LidarrArtist {
            id: int(&row, "Id"),
            artist_metadata_id: int(&row, "ArtistMetadataId"),
            foreign_artist_id: text(&row, "ForeignArtistId").unwrap_or_default(),
            name: text(&row, "Name").unwrap_or_default(),
            path: text(&row, "Path").unwrap_or_default(),
            monitored: flag(&row, "Monitored"),
            monitor_new_items: new_item_monitor_option(optional_i64(&row, "MonitorNewItems"))
                .to_owned(),
            quality_profile_id: int(&row, "QualityProfileId"),
            metadata_profile_id: int(&row, "MetadataProfileId"),
            tags: ids(&json(&row, "Tags")),
            added: text(&row, "Added").and_then(|date| date_time(&date)),
        });
    }
    for row in database
        .query(
            "SELECT al.\"Id\", al.\"ArtistMetadataId\", al.\"ForeignAlbumId\", al.\"Title\", \
             al.\"Monitored\", al.\"AnyReleaseOk\", \
             (SELECT r.\"ForeignReleaseId\" FROM \"AlbumReleases\" r \
              WHERE r.\"AlbumId\" = al.\"Id\" AND r.\"Monitored\" = 1 \
              ORDER BY r.\"Id\" LIMIT 1) AS \"MonitoredRelease\" \
             FROM \"Albums\" al ORDER BY al.\"Id\"",
        )
        .await?
    {
        data.albums.push(LidarrAlbum {
            id: int(&row, "Id"),
            artist_metadata_id: int(&row, "ArtistMetadataId"),
            foreign_album_id: text(&row, "ForeignAlbumId").unwrap_or_default(),
            title: text(&row, "Title").unwrap_or_default(),
            monitored: flag(&row, "Monitored"),
            any_release_ok: flag(&row, "AnyReleaseOk"),
            monitored_release: text(&row, "MonitoredRelease").filter(|id| !id.trim().is_empty()),
        });
    }
    let mut tracks: std::collections::HashMap<i32, Vec<String>> = std::collections::HashMap::new();
    for row in database
        .query(
            "SELECT \"TrackFileId\", \"ForeignTrackId\" FROM \"Tracks\" \
             WHERE \"TrackFileId\" > 0 ORDER BY \"Id\"",
        )
        .await?
    {
        if let Some(foreign) = text(&row, "ForeignTrackId") {
            tracks
                .entry(int(&row, "TrackFileId"))
                .or_default()
                .push(foreign);
        }
    }
    for row in rows(
        database,
        "TrackFiles",
        &[
            "Id",
            "AlbumId",
            "Path",
            "Size",
            "Modified",
            "DateAdded",
            "SceneName",
            "ReleaseGroup",
            "OriginalFilePath",
            "IndexerFlags",
            "Quality",
            "MediaInfo",
        ],
    )
    .await?
    {
        let id = int(&row, "Id");
        let Some(path) = text(&row, "Path").filter(|path| !path.trim().is_empty()) else {
            continue;
        };
        data.track_files.push(track_file(
            &row,
            id,
            path,
            tracks.remove(&id).unwrap_or_default(),
        ));
    }
    Ok(())
}

fn track_file(row: &Row, id: i32, path: String, foreign_track_ids: Vec<String>) -> LidarrTrackFile {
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
    let media_info = json(row, "MediaInfo");
    LidarrTrackFile {
        id,
        album_id: int(row, "AlbumId"),
        path,
        size: optional_i64(row, "Size").unwrap_or(0),
        modified: text(row, "Modified").and_then(|date| date_time(&date)),
        date_added: text(row, "DateAdded").and_then(|date| date_time(&date)),
        scene_name: present("SceneName"),
        release_group: present("ReleaseGroup"),
        original_file_path: present("OriginalFilePath"),
        indexer_flags: int(row, "IndexerFlags"),
        quality_id,
        revision_version: revision_int("version", 1),
        revision_real: revision_int("real", 0),
        revision_is_repack: revision
            .and_then(|revision| revision.get("isRepack")?.as_bool())
            .unwrap_or(false),
        media_info: if media_info.is_object() {
            media_info
        } else {
            Value::Object(serde_json::Map::new())
        },
        foreign_track_ids,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn monitoring_options_are_the_apis_names() {
        assert_eq!(monitor_option(Some(0)), "all");
        assert_eq!(monitor_option(Some(5)), "first");
        assert_eq!(monitor_option(Some(6)), "none");
        assert_eq!(monitor_option(Some(42)), "all");
        assert_eq!(new_item_monitor_option(Some(2)), "new");
        assert_eq!(new_item_monitor_option(None), "all");
    }

    #[test]
    fn metadata_lists_read_numbers_and_names() {
        let stored = json!([
            {"primaryAlbumType": 0, "allowed": true},
            {"primaryAlbumType": "EP", "allowed": false},
            {"PrimaryAlbumType": 2, "Allowed": true}
        ]);
        assert_eq!(
            metadata_items(&stored, "primaryAlbumType", &PRIMARY_ALBUM_TYPES).unwrap(),
            [
                MetadataItem {
                    id: 0,
                    allowed: true
                },
                MetadataItem {
                    id: 1,
                    allowed: false
                },
                MetadataItem {
                    id: 2,
                    allowed: true
                },
            ]
        );
        assert!(
            metadata_items(
                &json!([{"releaseStatus": 9, "allowed": true}]),
                "releaseStatus",
                &RELEASE_STATUSES
            )
            .is_err()
        );
        assert!(metadata_items(&json!("x"), "releaseStatus", &RELEASE_STATUSES).is_err());
    }
}
