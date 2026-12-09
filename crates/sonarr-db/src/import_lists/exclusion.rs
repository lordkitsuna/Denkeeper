//! Import list exclusions (D46): upstream's `ImportListExclusion`, with
//! the TMDB id beside the TVDB id.

use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExclusionRow {
    pub id: i32,
    pub tvdb_id: Option<i32>,
    pub tmdb_id: Option<i32>,
    pub title: String,
}

/// The API's sort keys (upstream's `id`, `title`, `tvdbId`, and `tmdbId`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExclusionSort {
    Id,
    Title,
    TvdbId,
    TmdbId,
}

impl ExclusionSort {
    fn key(self) -> &'static str {
        match self {
            ExclusionSort::Id => "id",
            ExclusionSort::Title => "title",
            ExclusionSort::TvdbId => "tvdbId",
            ExclusionSort::TmdbId => "tmdbId",
        }
    }
}

/// Every exclusion, by id.
pub async fn exclusions(pool: &PgPool) -> Result<Vec<ExclusionRow>, sqlx::Error> {
    sqlx::query_as!(
        ExclusionRow,
        "SELECT id, tvdb_id, tmdb_id, title FROM import_list_exclusions ORDER BY id"
    )
    .fetch_all(pool)
    .await
}

pub async fn exclusion(pool: &PgPool, id: i32) -> Result<Option<ExclusionRow>, sqlx::Error> {
    sqlx::query_as!(
        ExclusionRow,
        "SELECT id, tvdb_id, tmdb_id, title FROM import_list_exclusions WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await
}

pub async fn exclusion_count(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM import_list_exclusions"#)
        .fetch_one(pool)
        .await
}

/// One page; ties go by id.
pub async fn exclusion_page(
    pool: &PgPool,
    sort: ExclusionSort,
    ascending: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<ExclusionRow>, sqlx::Error> {
    sqlx::query_as!(
        ExclusionRow,
        r#"
        SELECT id, tvdb_id, tmdb_id, title FROM import_list_exclusions
        ORDER BY
            CASE WHEN $1 = 'title' AND $2 THEN lower(title) END ASC,
            CASE WHEN $1 = 'title' AND NOT $2 THEN lower(title) END DESC,
            CASE WHEN $1 = 'tvdbId' AND $2 THEN tvdb_id END ASC,
            CASE WHEN $1 = 'tvdbId' AND NOT $2 THEN tvdb_id END DESC,
            CASE WHEN $1 = 'tmdbId' AND $2 THEN tmdb_id END ASC,
            CASE WHEN $1 = 'tmdbId' AND NOT $2 THEN tmdb_id END DESC,
            CASE WHEN $2 THEN id END ASC,
            CASE WHEN NOT $2 THEN id END DESC
        LIMIT $3 OFFSET $4
        "#,
        sort.key(),
        ascending,
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

/// The exclusion that already has one of these ids, other than `id`.
pub async fn conflicting_exclusion(
    pool: &PgPool,
    id: i32,
    tvdb_id: Option<i32>,
    tmdb_id: Option<i32>,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT id FROM import_list_exclusions
        WHERE id <> $1 AND (tvdb_id = $2 OR tmdb_id = $3)
        LIMIT 1
        "#,
        id,
        tvdb_id,
        tmdb_id,
    )
    .fetch_optional(pool)
    .await
}

/// The new row's id.
pub async fn insert_exclusion(
    pool: &PgPool,
    tvdb_id: Option<i32>,
    tmdb_id: Option<i32>,
    title: &str,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO import_list_exclusions (tvdb_id, tmdb_id, title) VALUES ($1, $2, $3) RETURNING id",
        tvdb_id,
        tmdb_id,
        title,
    )
    .fetch_one(pool)
    .await
}

/// `false` if there is no such row.
pub async fn update_exclusion(pool: &PgPool, row: &ExclusionRow) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE import_list_exclusions SET tvdb_id = $2, tmdb_id = $3, title = $4 WHERE id = $1",
        row.id,
        row.tvdb_id,
        row.tmdb_id,
        row.title,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Unknown ids are ignored, as upstream.
pub async fn delete_exclusions(pool: &PgPool, ids: &[i32]) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM import_list_exclusions WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(())
}

/// Upstream's `SeriesDeletedEvent` handler with `addImportListExclusion`:
/// excludes the series by its TVDB and TMDB ids and title, unless one of
/// its ids is excluded already. Run before the series is deleted.
pub async fn exclude_series(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        WITH ids AS (
            SELECT s.title,
                   (SELECT external_id FROM series_external_ids
                    WHERE series_id = s.id AND provider = 'tvdb')::int4 AS tvdb_id,
                   (SELECT external_id FROM series_external_ids
                    WHERE series_id = s.id AND provider = 'tmdb')::int4 AS tmdb_id
            FROM series s WHERE s.id = $1
        )
        INSERT INTO import_list_exclusions (tvdb_id, tmdb_id, title)
        SELECT tvdb_id, tmdb_id, title FROM ids
        WHERE (tvdb_id IS NOT NULL OR tmdb_id IS NOT NULL)
          AND NOT EXISTS (
              SELECT 1 FROM import_list_exclusions e
              WHERE e.tvdb_id = ids.tvdb_id OR e.tmdb_id = ids.tmdb_id
          )
        "#,
        series_id,
    )
    .execute(connection)
    .await?;
    Ok(())
}
