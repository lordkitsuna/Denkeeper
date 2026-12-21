//! Radarr's import list exclusions (D159): movies import lists and
//! collections never add, by TMDB id.

use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieExclusionRow {
    pub id: i32,
    pub tmdb_id: i32,
    pub movie_title: String,
    /// 0 when unknown.
    pub movie_year: i32,
}

/// Radarr's sort keys for the paged list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovieExclusionSort {
    Id,
    MovieTitle,
    MovieYear,
    TmdbId,
}

impl MovieExclusionSort {
    fn key(self) -> &'static str {
        match self {
            MovieExclusionSort::Id => "id",
            MovieExclusionSort::MovieTitle => "movieTitle",
            MovieExclusionSort::MovieYear => "movieYear",
            MovieExclusionSort::TmdbId => "tmdbId",
        }
    }
}

/// Every exclusion, by id.
pub async fn movie_exclusions(pool: &PgPool) -> Result<Vec<MovieExclusionRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieExclusionRow,
        "SELECT id, tmdb_id, movie_title, movie_year FROM movie_import_list_exclusions ORDER BY id"
    )
    .fetch_all(pool)
    .await
}

pub async fn movie_exclusion(
    pool: &PgPool,
    id: i32,
) -> Result<Option<MovieExclusionRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieExclusionRow,
        "SELECT id, tmdb_id, movie_title, movie_year FROM movie_import_list_exclusions WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await
}

pub async fn movie_exclusion_count(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM movie_import_list_exclusions"#)
        .fetch_one(pool)
        .await
}

/// One page; ties go by id.
pub async fn movie_exclusion_page(
    pool: &PgPool,
    sort: MovieExclusionSort,
    ascending: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<MovieExclusionRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieExclusionRow,
        r#"
        SELECT id, tmdb_id, movie_title, movie_year FROM movie_import_list_exclusions
        ORDER BY
            CASE WHEN $1 = 'movieTitle' AND $2 THEN lower(movie_title) END ASC,
            CASE WHEN $1 = 'movieTitle' AND NOT $2 THEN lower(movie_title) END DESC,
            CASE WHEN $1 = 'movieYear' AND $2 THEN movie_year END ASC,
            CASE WHEN $1 = 'movieYear' AND NOT $2 THEN movie_year END DESC,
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

/// The exclusion of `tmdb_id` other than `id`.
pub async fn conflicting_movie_exclusion(
    pool: &PgPool,
    id: i32,
    tmdb_id: i32,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM movie_import_list_exclusions WHERE id <> $1 AND tmdb_id = $2",
        id,
        tmdb_id,
    )
    .fetch_optional(pool)
    .await
}

/// Radarr's `Add` for each: a TMDB id not excluded yet is stored, one
/// excluded already is left as it is. The rows of every TMDB id given,
/// in the order given.
pub async fn add_movie_exclusions(
    connection: &mut PgConnection,
    exclusions: &[(i32, String, i32)],
) -> Result<Vec<MovieExclusionRow>, sqlx::Error> {
    let tmdb_ids: Vec<i32> = exclusions.iter().map(|(tmdb_id, _, _)| *tmdb_id).collect();
    let titles: Vec<String> = exclusions
        .iter()
        .map(|(_, title, _)| title.clone())
        .collect();
    let years: Vec<i32> = exclusions.iter().map(|(_, _, year)| *year).collect();
    sqlx::query!(
        r#"
        INSERT INTO movie_import_list_exclusions (tmdb_id, movie_title, movie_year)
        SELECT DISTINCT ON (tmdb_id) tmdb_id, movie_title, movie_year
        FROM unnest($1::int4[], $2::text[], $3::int4[]) AS x (tmdb_id, movie_title, movie_year)
        ON CONFLICT (tmdb_id) DO NOTHING
        "#,
        &tmdb_ids,
        &titles,
        &years,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query_as!(
        MovieExclusionRow,
        r#"
        SELECT e.id, e.tmdb_id, e.movie_title, e.movie_year
        FROM unnest($1::int4[]) WITH ORDINALITY AS wanted (tmdb_id, n)
        JOIN movie_import_list_exclusions e ON e.tmdb_id = wanted.tmdb_id
        ORDER BY wanted.n
        "#,
        &tmdb_ids,
    )
    .fetch_all(connection)
    .await
}

/// `false` if there is no such row.
pub async fn update_movie_exclusion(
    pool: &PgPool,
    row: &MovieExclusionRow,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        UPDATE movie_import_list_exclusions SET tmdb_id = $2, movie_title = $3, movie_year = $4
        WHERE id = $1
        "#,
        row.id,
        row.tmdb_id,
        row.movie_title,
        row.movie_year,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Unknown ids are ignored, as Radarr.
pub async fn delete_movie_exclusions(pool: &PgPool, ids: &[i32]) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM movie_import_list_exclusions WHERE id = ANY($1)",
        ids
    )
    .execute(pool)
    .await?;
    Ok(())
}
