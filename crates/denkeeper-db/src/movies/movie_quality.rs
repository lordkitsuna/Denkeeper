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
        SELECT id, name, upgrade_allowed, cutoff, min_format_score, cutoff_format_score,
               min_upgrade_format_score, language, items
        FROM movie_quality_profiles ORDER BY id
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
            })
        })
        .collect()
}
