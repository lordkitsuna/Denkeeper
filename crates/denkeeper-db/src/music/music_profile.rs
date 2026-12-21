//! Music quality definition, quality profile and metadata profile rows
//! (D177); the lists are jsonb in `denkeeper_profiles::music_profiles`'s
//! shapes.

use denkeeper_profiles::music_profiles::{MetadataItem, MusicProfileItem};
use sqlx::PgPool;

/// A row of `music_quality_definitions`. Sizes in kilobits a second.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicQualityDefinitionRow {
    pub id: i32,
    /// Lidarr's quality id.
    pub quality: i32,
    pub title: String,
    pub weight: i32,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

/// A row of `music_quality_profiles`.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicQualityProfileRow {
    pub id: i32,
    pub name: String,
    pub upgrade_allowed: bool,
    pub cutoff: i32,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub items: Vec<MusicProfileItem>,
    /// (music custom format id, score) for the scores that are set; any
    /// other format scores 0.
    pub format_items: Vec<(i32, i32)>,
}

/// A row of `music_metadata_profiles`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicMetadataProfileRow {
    pub id: i32,
    pub name: String,
    pub primary_album_types: Vec<MetadataItem>,
    pub secondary_album_types: Vec<MetadataItem>,
    pub release_statuses: Vec<MetadataItem>,
}

fn decode<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, sqlx::Error> {
    serde_json::from_value(value).map_err(|error| sqlx::Error::Decode(Box::new(error)))
}

/// The definitions in weight order.
pub async fn music_quality_definitions(
    pool: &PgPool,
) -> Result<Vec<MusicQualityDefinitionRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicQualityDefinitionRow,
        r#"
        SELECT id, quality, title, weight, min_size, max_size, preferred_size
        FROM music_quality_definitions ORDER BY weight, id
        "#
    )
    .fetch_all(pool)
    .await
}

/// Every quality profile, by id. Items that don't read are a decode
/// error.
pub async fn music_quality_profiles(
    pool: &PgPool,
) -> Result<Vec<MusicQualityProfileRow>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT p.id, p.name, p.upgrade_allowed, p.cutoff, p.min_format_score,
               p.cutoff_format_score, p.items,
               array(SELECT f.custom_format_id FROM music_quality_profile_format_items f
                     WHERE f.quality_profile_id = p.id ORDER BY f.custom_format_id) AS "format_ids!",
               array(SELECT f.score FROM music_quality_profile_format_items f
                     WHERE f.quality_profile_id = p.id ORDER BY f.custom_format_id) AS "format_scores!"
        FROM music_quality_profiles p ORDER BY p.id
        "#
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(MusicQualityProfileRow {
                id: row.id,
                name: row.name,
                upgrade_allowed: row.upgrade_allowed,
                cutoff: row.cutoff,
                min_format_score: row.min_format_score,
                cutoff_format_score: row.cutoff_format_score,
                items: decode(row.items)?,
                format_items: row.format_ids.into_iter().zip(row.format_scores).collect(),
            })
        })
        .collect()
}

/// Every metadata profile, by id.
pub async fn music_metadata_profiles(
    pool: &PgPool,
) -> Result<Vec<MusicMetadataProfileRow>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT id, name, primary_album_types, secondary_album_types, release_statuses
        FROM music_metadata_profiles ORDER BY id
        "#
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(MusicMetadataProfileRow {
                id: row.id,
                name: row.name,
                primary_album_types: decode(row.primary_album_types)?,
                secondary_album_types: decode(row.secondary_album_types)?,
                release_statuses: decode(row.release_statuses)?,
            })
        })
        .collect()
}
