//! Reading upstream's tables (D35, D176, D177): the rows of one table, by
//! name, and a reader for each table that two or three of the programs
//! store with the same columns.

use denkeeper_notifications::Event;
use serde_json::Value;

use super::row_values::{
    dropped_specifications, flag, float, ids, int, json, optional_int, specifications, text,
};
use super::sqlite_reader::{ReadError, Row, UpstreamDatabase};
use super::upstream_model::{
    UpstreamAutoTag, UpstreamCustomFormat, UpstreamDelayProfile, UpstreamProvider,
    UpstreamQualityDefinition, UpstreamRemotePathMapping, UpstreamTag, provider,
};

/// Every row of `table` by id, with only the `wanted` columns it has (a
/// v4 or v5 difference reads as missing); none when there's no such table.
///
/// Never `SELECT *`: Sonarr keeps large values the import doesn't use
/// (`EpisodeFiles.MediaInfo` runs to hundreds of kB a row), and the
/// `sqlite3` program's JSON output slows to minutes on them.
pub(crate) async fn rows(
    database: &UpstreamDatabase,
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

/// `Tags`, as all three store them.
pub(crate) async fn read_tags(database: &UpstreamDatabase) -> Result<Vec<UpstreamTag>, ReadError> {
    let mut tags = Vec::new();
    for row in rows(database, "Tags", &["Id", "Label"]).await? {
        tags.push(UpstreamTag {
            id: int(&row, "Id"),
            label: text(&row, "Label").unwrap_or_default(),
        });
    }
    Ok(tags)
}

/// `QualityDefinitions`, as all three store them.
pub(crate) async fn read_quality_definitions(
    database: &UpstreamDatabase,
) -> Result<Vec<UpstreamQualityDefinition>, ReadError> {
    let mut definitions = Vec::new();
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
        definitions.push(UpstreamQualityDefinition {
            quality_id: int(&row, "Quality"),
            title: text(&row, "Title").unwrap_or_default(),
            min_size: float(&row, "MinSize"),
            max_size: float(&row, "MaxSize"),
            preferred_size: float(&row, "PreferredSize"),
        });
    }
    Ok(definitions)
}

/// `CustomFormats`, as all three store them.
pub(crate) async fn read_custom_formats(
    database: &UpstreamDatabase,
) -> Result<Vec<UpstreamCustomFormat>, ReadError> {
    let mut formats = Vec::new();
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
        formats.push(UpstreamCustomFormat {
            id: int(&row, "Id"),
            name: text(&row, "Name").unwrap_or_default(),
            include_when_renaming: flag(&row, "IncludeCustomFormatWhenRenaming"),
            specifications: specifications(&json(&row, "Specifications")),
            dropped_conditions: dropped_specifications(&json(&row, "Specifications")),
        });
    }
    Ok(formats)
}

/// `DelayProfiles` as Sonarr and Radarr store them (Lidarr keeps its
/// protocols in `Items`), in their order (`Order`).
pub(crate) async fn read_delay_profiles(
    database: &UpstreamDatabase,
) -> Result<Vec<UpstreamDelayProfile>, ReadError> {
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
    let mut profiles = Vec::new();
    for row in delay_rows {
        profiles.push(UpstreamDelayProfile {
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
    Ok(profiles)
}

/// The indexers or download clients of `table`, read with the program's
/// provider `columns`.
pub(crate) async fn read_providers(
    database: &UpstreamDatabase,
    table: &str,
    columns: &[&str],
) -> Result<Vec<UpstreamProvider>, ReadError> {
    let mut providers = Vec::new();
    for row in rows(database, table, columns).await? {
        providers.push(provider(&row));
    }
    Ok(providers)
}

/// Connections (`Notifications`): the program's provider `columns`, its
/// health warnings flag, and an `On…` column for each of its `events`.
pub(crate) async fn read_connections(
    database: &UpstreamDatabase,
    columns: &[&str],
    events: &[Event],
) -> Result<Vec<UpstreamProvider>, ReadError> {
    let event_columns: Vec<String> = events
        .iter()
        .map(|event| format!("On{}", event.name()))
        .collect();
    let connection_columns: Vec<&str> = columns
        .iter()
        .copied()
        .chain(["IncludeHealthWarnings"])
        .chain(event_columns.iter().map(String::as_str))
        .collect();
    let mut connections = Vec::new();
    for row in rows(database, "Notifications", &connection_columns).await? {
        let mut connection = provider(&row);
        connection.events = events
            .iter()
            .map(|event| event.name())
            .filter(|name| flag(&row, &format!("On{name}")))
            .map(str::to_owned)
            .collect();
        connection.include_health_warnings = flag(&row, "IncludeHealthWarnings");
        connections.push(connection);
    }
    Ok(connections)
}

/// `RemotePathMappings`, as all three store them.
pub(crate) async fn read_remote_path_mappings(
    database: &UpstreamDatabase,
) -> Result<Vec<UpstreamRemotePathMapping>, ReadError> {
    let mut mappings = Vec::new();
    for row in rows(
        database,
        "RemotePathMappings",
        &["Id", "Host", "RemotePath", "LocalPath"],
    )
    .await?
    {
        mappings.push(UpstreamRemotePathMapping {
            host: text(&row, "Host").unwrap_or_default(),
            remote_path: text(&row, "RemotePath").unwrap_or_default(),
            local_path: text(&row, "LocalPath").unwrap_or_default(),
        });
    }
    Ok(mappings)
}

/// Metadata consumers (`Metadata`) as Radarr and Lidarr store them: the
/// provider part, `enable` as stored.
pub(crate) async fn read_metadata_consumers(
    database: &UpstreamDatabase,
) -> Result<Vec<UpstreamProvider>, ReadError> {
    let mut consumers = Vec::new();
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
        consumers.push(consumer);
    }
    Ok(consumers)
}

/// `AutoTagging` rules as Radarr and Lidarr store them.
pub(crate) async fn read_auto_tags(
    database: &UpstreamDatabase,
) -> Result<Vec<UpstreamAutoTag>, ReadError> {
    let mut rules = Vec::new();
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
        rules.push(UpstreamAutoTag {
            name: text(&row, "Name").unwrap_or_default(),
            remove_tags_automatically: flag(&row, "RemoveTagsAutomatically"),
            tags: ids(&json(&row, "Tags")),
            conditions: specifications(&json(&row, "Specifications")),
            dropped_conditions: dropped_specifications(&json(&row, "Specifications")),
        });
    }
    Ok(rules)
}

/// The row counts of the `tables` not imported, each `(table, condition)`
/// counting the rows that match its SQL condition; tables that aren't
/// there and counts of 0 are left out.
pub(crate) async fn count_not_imported(
    database: &UpstreamDatabase,
    tables: &[(&'static str, &str)],
) -> Result<Vec<(&'static str, i64)>, ReadError> {
    let mut not_imported = Vec::new();
    for (table, counts) in tables {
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
            not_imported.push((*table, count));
        }
    }
    Ok(not_imported)
}
