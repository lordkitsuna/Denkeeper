//! Lidarr's import list exclusions (D177): artists and albums, by their
//! MusicBrainz id, that music import lists never add and an artist's
//! refresh leaves out.

use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicExclusionRow {
    pub id: i32,
    /// An artist's or an album's MusicBrainz id.
    pub foreign_id: String,
    /// The artist's name, or `Artist - Album` for an album.
    pub name: String,
}

/// Every exclusion, by id.
pub async fn music_exclusions(pool: &PgPool) -> Result<Vec<MusicExclusionRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicExclusionRow,
        "SELECT id, foreign_id, name FROM music_import_list_exclusions ORDER BY id"
    )
    .fetch_all(pool)
    .await
}

pub async fn music_exclusion(
    pool: &PgPool,
    id: i32,
) -> Result<Option<MusicExclusionRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicExclusionRow,
        "SELECT id, foreign_id, name FROM music_import_list_exclusions WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await
}

/// Another exclusion of `foreign_id` than `id`'s, if any.
pub async fn conflicting_music_exclusion(
    pool: &PgPool,
    id: i32,
    foreign_id: &str,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM music_import_list_exclusions WHERE foreign_id = $1 AND id <> $2",
        foreign_id,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Stores a new exclusion; a unique violation when `foreign_id` is
/// excluded already.
pub async fn insert_music_exclusion(
    pool: &PgPool,
    foreign_id: &str,
    name: &str,
) -> Result<MusicExclusionRow, sqlx::Error> {
    sqlx::query_as!(
        MusicExclusionRow,
        "INSERT INTO music_import_list_exclusions (foreign_id, name) VALUES ($1, $2)
         RETURNING id, foreign_id, name",
        foreign_id,
        name
    )
    .fetch_one(pool)
    .await
}

/// Excludes `foreign_id` unless it is already (Lidarr's handlers of
/// deleted artists and albums), in the caller's transaction: the delete's,
/// so the exclusion stands or falls with it.
pub async fn exclude_music(
    connection: &mut PgConnection,
    foreign_id: &str,
    name: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO music_import_list_exclusions (foreign_id, name) VALUES ($1, $2)
         ON CONFLICT (foreign_id) DO NOTHING",
        foreign_id,
        name
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Whether the row was there to update.
pub async fn update_music_exclusion(
    pool: &PgPool,
    row: &MusicExclusionRow,
) -> Result<bool, sqlx::Error> {
    let updated = sqlx::query!(
        "UPDATE music_import_list_exclusions SET foreign_id = $2, name = $3 WHERE id = $1",
        row.id,
        row.foreign_id,
        row.name
    )
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() > 0)
}

pub async fn delete_music_exclusion(pool: &PgPool, id: i32) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM music_import_list_exclusions WHERE id = $1", id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Removes the exclusions of `foreign_ids` (Lidarr's `AddAlbumService`
/// removing those that would keep an added album and its artist out), in
/// the caller's transaction: the album's add.
pub async fn unexclude_music(
    connection: &mut PgConnection,
    foreign_ids: &[String],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM music_import_list_exclusions WHERE foreign_id = ANY($1)",
        foreign_ids
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Which of `foreign_ids` are excluded.
pub async fn excluded_music_ids(
    pool: &PgPool,
    foreign_ids: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT foreign_id FROM music_import_list_exclusions WHERE foreign_id = ANY($1)",
        foreign_ids
    )
    .fetch_all(pool)
    .await
}
