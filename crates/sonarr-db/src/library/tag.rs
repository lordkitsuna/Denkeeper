//! Tags: labels that link series, indexers and download clients
//! (upstream's `Tags`). Labels compare without letter case.

use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub id: i32,
    pub label: String,
}

/// Every tag, by id.
pub async fn tags(pool: &PgPool) -> Result<Vec<Tag>, sqlx::Error> {
    sqlx::query_as!(Tag, "SELECT id, label FROM tags ORDER BY id")
        .fetch_all(pool)
        .await
}

/// The tag with this label (any letter case), created if there is none.
pub async fn ensure_tag(connection: &mut PgConnection, label: &str) -> Result<i32, sqlx::Error> {
    if let Some(id) =
        sqlx::query_scalar!("SELECT id FROM tags WHERE lower(label) = lower($1)", label)
            .fetch_optional(&mut *connection)
            .await?
    {
        return Ok(id);
    }
    sqlx::query_scalar!("INSERT INTO tags (label) VALUES ($1) RETURNING id", label)
        .fetch_one(connection)
        .await
}
