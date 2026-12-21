//! Custom format rows (D27), the shows' and the movies' (D104): the
//! conditions as jsonb in
//! `denkeeper_profiles::custom_format::StoredSpecification`'s shape.

use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::{CustomFormat, StoredSpecification};
use serde_json::Value;
use sqlx::{Connection, PgPool};

/// Why a format can't be saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveFormatError {
    /// Upstream's "Must be unique." on the name.
    #[error("Must be unique.")]
    NameTaken,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

struct Row {
    id: i32,
    name: String,
    include_custom_format_when_renaming: bool,
    specifications: Value,
}

/// The `library` column's values.
const SERIES: &str = "series";
const MOVIES: &str = "movies";
const MUSIC: &str = "music";

fn decode(row: Row, library: Library) -> Result<CustomFormat, sqlx::Error> {
    let stored: Vec<StoredSpecification> = serde_json::from_value(row.specifications)
        .map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
    let specifications = stored
        .iter()
        .map(|specification| specification.to_specification_in(library))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|message| sqlx::Error::Decode(message.into()))?;
    Ok(CustomFormat {
        id: row.id,
        name: row.name,
        include_when_renaming: row.include_custom_format_when_renaming,
        specifications,
    })
}

fn specifications_json(format: &CustomFormat) -> Value {
    Value::Array(
        format
            .specifications
            .iter()
            .map(|specification| {
                serde_json::to_value(StoredSpecification::from(specification))
                    .unwrap_or(Value::Null)
            })
            .collect(),
    )
}

fn name_taken(error: sqlx::Error) -> SaveFormatError {
    match error {
        sqlx::Error::Database(ref database) if database.is_unique_violation() => {
            SaveFormatError::NameTaken
        }
        other => SaveFormatError::Database(other),
    }
}

fn column(library: Library) -> &'static str {
    match library {
        Library::Series => SERIES,
        Library::Movies => MOVIES,
        Library::Music => MUSIC,
    }
}

/// Every format of the library, by id.
pub async fn formats_in(pool: &PgPool, library: Library) -> Result<Vec<CustomFormat>, sqlx::Error> {
    sqlx::query_as!(
        Row,
        r#"
        SELECT id, name, include_custom_format_when_renaming, specifications
        FROM custom_formats WHERE library = $1 ORDER BY id
        "#,
        column(library),
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|row| decode(row, library))
    .collect()
}

/// The library's format with this id.
pub async fn format_in(
    pool: &PgPool,
    library: Library,
    id: i32,
) -> Result<Option<CustomFormat>, sqlx::Error> {
    sqlx::query_as!(
        Row,
        r#"
        SELECT id, name, include_custom_format_when_renaming, specifications
        FROM custom_formats WHERE id = $1 AND library = $2
        "#,
        id,
        column(library),
    )
    .fetch_optional(pool)
    .await?
    .map(|row| decode(row, library))
    .transpose()
}

/// Adds a format to the library (its `id` is ignored); it scores 0 in
/// every profile until a profile says otherwise.
pub async fn insert_format_in(
    pool: &PgPool,
    library: Library,
    format: &CustomFormat,
) -> Result<i32, SaveFormatError> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO custom_formats (name, include_custom_format_when_renaming, specifications, library)
        VALUES ($1, $2, $3, $4)
        RETURNING id
        "#,
        format.name,
        format.include_when_renaming,
        specifications_json(format),
        column(library),
    )
    .fetch_one(pool)
    .await
    .map_err(name_taken)
}

/// Replaces the library's format with `format.id`. False when there is none.
pub async fn update_format_in(
    pool: &PgPool,
    library: Library,
    format: &CustomFormat,
) -> Result<bool, SaveFormatError> {
    let updated = sqlx::query!(
        r#"
        UPDATE custom_formats
        SET name = $2, include_custom_format_when_renaming = $3, specifications = $4
        WHERE id = $1 AND library = $5
        "#,
        format.id,
        format.name,
        format.include_when_renaming,
        specifications_json(format),
        column(library),
    )
    .execute(pool)
    .await
    .map_err(name_taken)?
    .rows_affected();
    Ok(updated > 0)
}

/// Sets `includeCustomFormatWhenRenaming` on the library's formats
/// (upstream's bulk update); unknown ids are ignored.
pub async fn set_include_when_renaming_in(
    pool: &PgPool,
    library: Library,
    ids: &[i32],
    include: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE custom_formats SET include_custom_format_when_renaming = $2 WHERE id = ANY($1) AND library = $3",
        ids,
        include,
        column(library),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes the library's formats (their scores go along). With no format
/// of the library left, its profiles' format scores reset, as upstream's
/// `CustomFormatDeletedEvent`.
pub async fn delete_formats_in(
    pool: &PgPool,
    library: Library,
    ids: &[i32],
) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    sqlx::query!(
        "DELETE FROM custom_formats WHERE id = ANY($1) AND library = $2",
        ids,
        column(library),
    )
    .execute(&mut *transaction)
    .await?;
    match library {
        Library::Series => {
            sqlx::query!(
                r#"
                UPDATE quality_profiles
                SET min_format_score = 0, cutoff_format_score = 0, min_upgrade_format_score = 1
                WHERE NOT EXISTS (SELECT 1 FROM custom_formats WHERE library = 'series')
                "#
            )
            .execute(&mut *transaction)
            .await?;
        }
        Library::Movies => {
            sqlx::query!(
                r#"
                UPDATE movie_quality_profiles
                SET min_format_score = 0, cutoff_format_score = 0, min_upgrade_format_score = 1
                WHERE NOT EXISTS (SELECT 1 FROM custom_formats WHERE library = 'movies')
                "#
            )
            .execute(&mut *transaction)
            .await?;
        }
        Library::Music => {
            sqlx::query!(
                r#"
                UPDATE music_quality_profiles
                SET min_format_score = 0, cutoff_format_score = 0
                WHERE NOT EXISTS (SELECT 1 FROM custom_formats WHERE library = 'music')
                "#
            )
            .execute(&mut *transaction)
            .await?;
        }
    }
    transaction.commit().await
}

/// Every series format by id.
pub async fn custom_formats(pool: &PgPool) -> Result<Vec<CustomFormat>, sqlx::Error> {
    formats_in(pool, Library::Series).await
}

pub async fn custom_format(pool: &PgPool, id: i32) -> Result<Option<CustomFormat>, sqlx::Error> {
    format_in(pool, Library::Series, id).await
}

/// Adds a series format.
pub async fn insert_custom_format(
    pool: &PgPool,
    format: &CustomFormat,
) -> Result<i32, SaveFormatError> {
    insert_format_in(pool, Library::Series, format).await
}

/// Replaces a series format. False when there is none.
pub async fn update_custom_format(
    pool: &PgPool,
    format: &CustomFormat,
) -> Result<bool, SaveFormatError> {
    update_format_in(pool, Library::Series, format).await
}

/// Sets `includeCustomFormatWhenRenaming` on series formats.
pub async fn set_include_when_renaming(
    pool: &PgPool,
    ids: &[i32],
    include: bool,
) -> Result<(), sqlx::Error> {
    set_include_when_renaming_in(pool, Library::Series, ids, include).await
}

/// Deletes series formats.
pub async fn delete_custom_formats(pool: &PgPool, ids: &[i32]) -> Result<(), sqlx::Error> {
    delete_formats_in(pool, Library::Series, ids).await
}
