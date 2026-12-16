//! Movie quality definition and profile rows (D100); the item list is jsonb
//! in `denkeeper_profiles::movie_profiles`'s shape.

use denkeeper_profiles::movie_profiles::MovieProfileItem;
use sqlx::PgPool;

/// A row of `movie_quality_definitions`. Sizes in MB per minute.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieQualityDefinitionRow {
    pub id: i32,
    /// Radarr's quality id.
    pub quality: i32,
    pub title: String,
    pub weight: i32,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

/// A row of `movie_quality_profiles`.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieQualityProfileRow {
    pub id: i32,
    pub name: String,
    pub upgrade_allowed: bool,
    pub cutoff: i32,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub min_upgrade_format_score: i32,
    /// A Radarr language id (-2: Original).
    pub language: i32,
    pub items: Vec<MovieProfileItem>,
    /// (movie custom format id, score) for the scores that are set; any
    /// other format scores 0 (D104).
    pub format_items: Vec<(i32, i32)>,
}

/// The definitions in weight order.
pub async fn movie_quality_definitions(
    pool: &PgPool,
) -> Result<Vec<MovieQualityDefinitionRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieQualityDefinitionRow,
        r#"
        SELECT id, quality, title, weight, min_size, max_size, preferred_size
        FROM movie_quality_definitions ORDER BY weight, id
        "#
    )
    .fetch_all(pool)
    .await
}

/// Every profile, by id. Items that don't read are a decode error.
pub async fn movie_quality_profiles(
    pool: &PgPool,
) -> Result<Vec<MovieQualityProfileRow>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT p.id, p.name, p.upgrade_allowed, p.cutoff, p.min_format_score,
               p.cutoff_format_score, p.min_upgrade_format_score, p.language, p.items,
               array(SELECT f.custom_format_id FROM movie_quality_profile_format_items f
                     WHERE f.quality_profile_id = p.id ORDER BY f.custom_format_id) AS "format_ids!",
               array(SELECT f.score FROM movie_quality_profile_format_items f
                     WHERE f.quality_profile_id = p.id ORDER BY f.custom_format_id) AS "format_scores!"
        FROM movie_quality_profiles p ORDER BY p.id
        "#
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(MovieQualityProfileRow {
                id: row.id,
                name: row.name,
                upgrade_allowed: row.upgrade_allowed,
                cutoff: row.cutoff,
                min_format_score: row.min_format_score,
                cutoff_format_score: row.cutoff_format_score,
                min_upgrade_format_score: row.min_upgrade_format_score,
                language: row.language,
                items: serde_json::from_value(row.items)
                    .map_err(|error| sqlx::Error::Decode(Box::new(error)))?,
                format_items: row.format_ids.into_iter().zip(row.format_scores).collect(),
            })
        })
        .collect()
}

/// A movie quality profile as written (new or edited).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieQualityProfileInput {
    pub name: String,
    pub upgrade_allowed: bool,
    pub cutoff: i32,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub min_upgrade_format_score: i32,
    pub language: i32,
    pub items: Vec<MovieProfileItem>,
    /// (movie custom format id, score); written in full, replacing the
    /// old scores.
    pub format_items: Vec<(i32, i32)>,
}

fn items_json(items: &[MovieProfileItem]) -> Result<serde_json::Value, sqlx::Error> {
    serde_json::to_value(items).map_err(|error| sqlx::Error::Encode(Box::new(error)))
}

/// Replaces a profile's format scores (zeros aren't stored).
async fn write_format_items(
    connection: &mut sqlx::PgConnection,
    id: i32,
    format_items: &[(i32, i32)],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM movie_quality_profile_format_items WHERE quality_profile_id = $1",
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
        INSERT INTO movie_quality_profile_format_items (quality_profile_id, custom_format_id, score)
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
pub async fn insert_movie_quality_profile(
    pool: &PgPool,
    profile: &MovieQualityProfileInput,
) -> Result<i32, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO movie_quality_profiles
            (name, upgrade_allowed, cutoff, min_format_score, cutoff_format_score,
             min_upgrade_format_score, language, items)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING id
        "#,
        profile.name,
        profile.upgrade_allowed,
        profile.cutoff,
        profile.min_format_score,
        profile.cutoff_format_score,
        profile.min_upgrade_format_score,
        profile.language,
        items_json(&profile.items)?,
    )
    .fetch_one(&mut *transaction)
    .await?;
    write_format_items(&mut transaction, id, &profile.format_items).await?;
    transaction.commit().await?;
    Ok(id)
}

/// Replaces a profile and its format scores; `false` if it is gone.
pub async fn update_movie_quality_profile(
    pool: &PgPool,
    id: i32,
    profile: &MovieQualityProfileInput,
) -> Result<bool, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let done = sqlx::query!(
        r#"
        UPDATE movie_quality_profiles SET
            name = $2, upgrade_allowed = $3, cutoff = $4, min_format_score = $5,
            cutoff_format_score = $6, min_upgrade_format_score = $7, language = $8, items = $9
        WHERE id = $1
        "#,
        id,
        profile.name,
        profile.upgrade_allowed,
        profile.cutoff,
        profile.min_format_score,
        profile.cutoff_format_score,
        profile.min_upgrade_format_score,
        profile.language,
        items_json(&profile.items)?,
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

/// Why a movie profile wasn't deleted.
#[derive(Debug, thiserror::Error)]
pub enum DeleteMovieProfileError {
    /// Upstream's `QualityProfileInUseException` message.
    #[error("QualityProfile [{0}] is in use.")]
    InUse(i32),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Deletes a profile; `false` if it was gone. One a movie uses is refused
/// by its foreign key.
pub async fn delete_movie_quality_profile(
    pool: &PgPool,
    id: i32,
) -> Result<bool, DeleteMovieProfileError> {
    match sqlx::query!("DELETE FROM movie_quality_profiles WHERE id = $1", id)
        .execute(pool)
        .await
    {
        Ok(done) => Ok(done.rows_affected() > 0),
        Err(sqlx::Error::Database(error)) if error.is_foreign_key_violation() => {
            Err(DeleteMovieProfileError::InUse(id))
        }
        Err(error) => Err(error.into()),
    }
}

/// A definition's user fields.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieQualityDefinitionInput {
    pub id: i32,
    pub title: String,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

/// Writes the titles and sizes in one transaction; unknown ids are
/// skipped. Returns how many were updated.
pub async fn update_movie_quality_definitions(
    pool: &PgPool,
    definitions: &[MovieQualityDefinitionInput],
) -> Result<u64, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let mut updated = 0;
    for definition in definitions {
        updated += sqlx::query!(
            r#"
            UPDATE movie_quality_definitions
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
