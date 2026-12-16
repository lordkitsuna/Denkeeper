//! Quality definition rows: upstream's qualities with the user's titles.

use denkeeper_parser::quality::Quality;
use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityDefinitionRow {
    pub id: i32,
    pub quality: Quality,
    pub title: String,
}

impl QualityDefinitionRow {
    /// Upstream's weight, not stored (D24).
    #[must_use]
    pub fn weight(&self) -> i32 {
        self.quality.default_weight()
    }
}

fn row(id: i32, quality: i32, title: String) -> Option<QualityDefinitionRow> {
    Some(QualityDefinitionRow {
        id,
        quality: Quality::by_id(quality)?,
        title,
    })
}

/// Every definition by weight, then id (upstream's `All`).
pub async fn quality_definitions(pool: &PgPool) -> Result<Vec<QualityDefinitionRow>, sqlx::Error> {
    let rows = sqlx::query!("SELECT id, quality, title FROM quality_definitions ORDER BY id")
        .fetch_all(pool)
        .await?;
    let mut definitions: Vec<QualityDefinitionRow> = rows
        .into_iter()
        .filter_map(|found| row(found.id, found.quality, found.title))
        .collect();
    definitions.sort_by_key(|definition| (definition.weight(), definition.id));
    Ok(definitions)
}

pub async fn quality_definition(
    pool: &PgPool,
    id: i32,
) -> Result<Option<QualityDefinitionRow>, sqlx::Error> {
    let found = sqlx::query!(
        "SELECT id, quality, title FROM quality_definitions WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await?;
    Ok(found.and_then(|found| row(found.id, found.quality, found.title)))
}

/// Sets the titles of the given definitions, all or nothing. Returns the
/// ids that don't exist (nothing is changed then).
pub async fn update_definition_titles(
    connection: &mut PgConnection,
    titles: &[(i32, String)],
) -> Result<Vec<i32>, sqlx::Error> {
    use sqlx::Connection;

    let mut transaction = connection.begin().await?;
    let mut missing = Vec::new();
    for (id, title) in titles {
        let updated = sqlx::query!(
            "UPDATE quality_definitions SET title = $2 WHERE id = $1",
            id,
            title
        )
        .execute(&mut *transaction)
        .await?
        .rows_affected();
        if updated == 0 {
            missing.push(*id);
        }
    }
    if missing.is_empty() {
        transaction.commit().await?;
    }
    Ok(missing)
}
