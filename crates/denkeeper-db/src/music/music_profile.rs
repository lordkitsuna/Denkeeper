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

fn encode<T: serde::Serialize>(value: &T) -> Result<serde_json::Value, sqlx::Error> {
    serde_json::to_value(value).map_err(|error| sqlx::Error::Encode(Box::new(error)))
}

/// A definition's user fields.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicQualityDefinitionInput {
    pub id: i32,
    pub title: String,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

/// Writes the titles and sizes in one transaction; unknown ids are
/// skipped. Returns how many were updated.
pub async fn update_music_quality_definitions(
    pool: &PgPool,
    definitions: &[MusicQualityDefinitionInput],
) -> Result<u64, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let mut updated = 0;
    for definition in definitions {
        updated += sqlx::query!(
            r#"
            UPDATE music_quality_definitions
            SET title = $2, min_size = $3, max_size = $4, preferred_size = $5
            WHERE id = $1
            "#,
            definition.id,
            definition.title,
            definition.min_size,
            definition.max_size,
            definition.preferred_size,
        )
        .execute(&mut *transaction)
        .await?
        .rows_affected();
    }
    transaction.commit().await?;
    Ok(updated)
}

/// A music quality profile as written (new or edited).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicQualityProfileInput {
    pub name: String,
    pub upgrade_allowed: bool,
    pub cutoff: i32,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub items: Vec<MusicProfileItem>,
    /// (music custom format id, score); written in full, replacing the
    /// old scores.
    pub format_items: Vec<(i32, i32)>,
}

/// Replaces a profile's format scores (zeros aren't stored).
async fn write_format_items(
    connection: &mut sqlx::PgConnection,
    id: i32,
    format_items: &[(i32, i32)],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM music_quality_profile_format_items WHERE quality_profile_id = $1",
        id
    )
    .execute(&mut *connection)
    .await?;
    let (formats, scores): (Vec<i32>, Vec<i32>) = format_items
        .iter()
        .filter(|(_, score)| *score != 0)
        .copied()
        .unzip();
    sqlx::query!(
        r#"
        INSERT INTO music_quality_profile_format_items (quality_profile_id, custom_format_id, score)
        SELECT $1, format, score FROM unnest($2::integer[], $3::integer[]) AS t (format, score)
        "#,
        id,
        &formats,
        &scores,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Adds a profile with its format scores; returns its id.
pub async fn insert_music_quality_profile(
    pool: &PgPool,
    profile: &MusicQualityProfileInput,
) -> Result<i32, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO music_quality_profiles
            (name, upgrade_allowed, cutoff, min_format_score, cutoff_format_score, items)
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id
        "#,
        profile.name,
        profile.upgrade_allowed,
        profile.cutoff,
        profile.min_format_score,
        profile.cutoff_format_score,
        encode(&profile.items)?,
    )
    .fetch_one(&mut *transaction)
    .await?;
    write_format_items(&mut transaction, id, &profile.format_items).await?;
    transaction.commit().await?;
    Ok(id)
}

/// Replaces a profile and its format scores; `false` if it is gone.
pub async fn update_music_quality_profile(
    pool: &PgPool,
    id: i32,
    profile: &MusicQualityProfileInput,
) -> Result<bool, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let done = sqlx::query!(
        r#"
        UPDATE music_quality_profiles SET
            name = $2, upgrade_allowed = $3, cutoff = $4, min_format_score = $5,
            cutoff_format_score = $6, items = $7
        WHERE id = $1
        "#,
        id,
        profile.name,
        profile.upgrade_allowed,
        profile.cutoff,
        profile.min_format_score,
        profile.cutoff_format_score,
        encode(&profile.items)?,
    )
    .execute(&mut *transaction)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write_format_items(&mut transaction, id, &profile.format_items).await?;
    transaction.commit().await?;
    Ok(true)
}

/// Why a music profile wasn't deleted.
#[derive(Debug, thiserror::Error)]
pub enum DeleteMusicProfileError {
    /// An artist or a root folder's add defaults use it (upstream's
    /// `QualityProfileInUseException` or `MetadataProfileInUseException`);
    /// holds the profile's name.
    #[error("in use: {0}")]
    InUse(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Deletes a quality profile; `false` if it was gone. One an artist or a
/// root folder uses is refused by their foreign keys.
pub async fn delete_music_quality_profile(
    pool: &PgPool,
    id: i32,
) -> Result<bool, DeleteMusicProfileError> {
    let name = sqlx::query_scalar!("SELECT name FROM music_quality_profiles WHERE id = $1", id)
        .fetch_optional(pool)
        .await?;
    let Some(name) = name else {
        return Ok(false);
    };
    match sqlx::query!("DELETE FROM music_quality_profiles WHERE id = $1", id)
        .execute(pool)
        .await
    {
        Ok(done) => Ok(done.rows_affected() > 0),
        Err(sqlx::Error::Database(error)) if error.is_foreign_key_violation() => {
            Err(DeleteMusicProfileError::InUse(name))
        }
        Err(error) => Err(error.into()),
    }
}

/// A metadata profile as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicMetadataProfileInput {
    pub name: String,
    pub primary_album_types: Vec<MetadataItem>,
    pub secondary_album_types: Vec<MetadataItem>,
    pub release_statuses: Vec<MetadataItem>,
}

/// Adds a metadata profile; returns its id. A name in use is a unique
/// violation.
pub async fn insert_music_metadata_profile(
    pool: &PgPool,
    profile: &MusicMetadataProfileInput,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO music_metadata_profiles
            (name, primary_album_types, secondary_album_types, release_statuses)
        VALUES ($1, $2, $3, $4)
        RETURNING id
        "#,
        profile.name,
        encode(&profile.primary_album_types)?,
        encode(&profile.secondary_album_types)?,
        encode(&profile.release_statuses)?,
    )
    .fetch_one(pool)
    .await
}

/// Replaces a metadata profile; `false` if it is gone.
pub async fn update_music_metadata_profile(
    pool: &PgPool,
    id: i32,
    profile: &MusicMetadataProfileInput,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        UPDATE music_metadata_profiles SET
            name = $2, primary_album_types = $3, secondary_album_types = $4,
            release_statuses = $5
        WHERE id = $1
        "#,
        id,
        profile.name,
        encode(&profile.primary_album_types)?,
        encode(&profile.secondary_album_types)?,
        encode(&profile.release_statuses)?,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Deletes a metadata profile; `false` if it was gone. One an artist or
/// a root folder uses is refused by their foreign keys; the caller
/// refuses "None".
pub async fn delete_music_metadata_profile(
    pool: &PgPool,
    id: i32,
) -> Result<bool, DeleteMusicProfileError> {
    let name = sqlx::query_scalar!("SELECT name FROM music_metadata_profiles WHERE id = $1", id)
        .fetch_optional(pool)
        .await?;
    let Some(name) = name else {
        return Ok(false);
    };
    match sqlx::query!("DELETE FROM music_metadata_profiles WHERE id = $1", id)
        .execute(pool)
        .await
    {
        Ok(done) => Ok(done.rows_affected() > 0),
        Err(sqlx::Error::Database(error)) if error.is_foreign_key_violation() => {
            Err(DeleteMusicProfileError::InUse(name))
        }
        Err(error) => Err(error.into()),
    }
}
