//! What the import reads from a Lidarr database (D177, 19l), typed. Read
//! by column name with defaults for missing columns, as the Sonarr and
//! Radarr readers (D35, D176), whose helpers it shares: Lidarr's
//! encodings are theirs (`Datastore/Converters`), with Lidarr's quality
//! numbers, album types and monitoring options.

use denkeeper_organizer::ColonReplacement;
use denkeeper_organizer::track_file_name_builder::MusicNamingConfig;
use denkeeper_profiles::music_profiles::{
    AlbumKind, MetadataItem, MusicProfileItem, PRIMARY_ALBUM_TYPES, RELEASE_STATUSES,
    SECONDARY_ALBUM_TYPES,
};
use serde_json::Value;

use crate::radarr_import::radarr_model::profile_items;
use crate::sonarr_import::sonarr_model::{
    SonarrCustomFormat, SonarrDelayProfile, SonarrQualityDefinition, SonarrTag, flag, float,
    format_items, ids, int, json, optional_i64, optional_int, rows, specifications, terms, text,
};
use crate::sonarr_import::sqlite_reader::{ReadError, SonarrDatabase};

/// Everything the import uses, plus counts of what it doesn't bring over.
#[derive(Debug, Clone, Default)]
pub struct LidarrData {
    /// Upstream's migration number, when known.
    pub schema_version: Option<i64>,
    pub tags: Vec<SonarrTag>,
    pub root_folders: Vec<LidarrRootFolder>,
    /// Sizes in kilobits a second, as Denkeeper keeps them.
    pub quality_definitions: Vec<SonarrQualityDefinition>,
    pub custom_formats: Vec<SonarrCustomFormat>,
    pub quality_profiles: Vec<LidarrQualityProfile>,
    pub metadata_profiles: Vec<LidarrMetadataProfile>,
    /// In Lidarr's order (`Order`); the default (its id 1) last.
    pub delay_profiles: Vec<SonarrDelayProfile>,
    pub release_profiles: Vec<LidarrReleaseProfile>,
    /// Lidarr's naming settings, when it has its row.
    pub naming: Option<MusicNamingConfig>,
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
fn delay_profile(row: &crate::sonarr_import::sqlite_reader::Row) -> SonarrDelayProfile {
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
    SonarrDelayProfile {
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
const NOT_IMPORTED: &[(&str, &str)] = &[
    ("Artists", "true"),
    ("TrackFiles", "true"),
    ("ImportListExclusions", "true"),
    ("Indexers", "true"),
    ("DownloadClients", "true"),
    ("Notifications", "true"),
    ("RemotePathMappings", "true"),
    ("ImportLists", "true"),
    ("Metadata", "\"Enable\" = 1"),
    ("AutoTagging", "true"),
    ("History", "true"),
    ("Blocklist", "true"),
];

/// Reads everything the import uses.
pub async fn read_lidarr(database: &SonarrDatabase) -> Result<LidarrData, ReadError> {
    let mut data = LidarrData {
        schema_version: database.schema_version().await?,
        ..LidarrData::default()
    };
    for row in rows(database, "Tags", &["Id", "Label"]).await? {
        data.tags.push(SonarrTag {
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
        data.quality_definitions.push(SonarrQualityDefinition {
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
