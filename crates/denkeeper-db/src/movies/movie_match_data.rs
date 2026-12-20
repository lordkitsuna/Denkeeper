//! Loads what movie matching needs (D128): every movie's identity, with
//! its clean alternative and translated titles.

use denkeeper_matching::find_movie::MovieIdentity;
use sqlx::PgPool;

/// Every movie as matching recognizes it, in one query.
///
/// # Errors
/// The database's.
pub async fn movie_identities(pool: &PgPool) -> Result<Vec<MovieIdentity>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT m.id, m.tmdb_id, m.imdb_id, m.year, m.secondary_year, m.clean_title,
               m.clean_original_title,
               COALESCE((SELECT array_agg(a.clean_title ORDER BY a.id)
                         FROM movie_alternative_titles a
                         WHERE a.movie_id = m.id AND a.clean_title <> ''), '{}')
                   AS "alternative_titles!",
               COALESCE((SELECT array_agg(t.clean_title ORDER BY t.id)
                         FROM movie_translations t WHERE t.movie_id = m.id), '{}')
                   AS "translations!"
        FROM movies m
        ORDER BY m.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| MovieIdentity {
            id: row.id,
            tmdb_id: row.tmdb_id,
            imdb_id: row.imdb_id,
            year: row.year,
            secondary_year: row.secondary_year,
            clean_title: row.clean_title,
            clean_original_title: row.clean_original_title,
            alternative_titles: row.alternative_titles,
            translations: row.translations,
        })
        .collect())
}
