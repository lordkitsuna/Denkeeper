//! A movie's cast and crew (`movie_credits`; D147): Radarr's `Credits`,
//! replaced on each refresh with the ids of unchanged roles kept.

use sqlx::{PgConnection, PgPool};

/// A row of `movie_credits`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieCredit {
    pub id: i32,
    pub movie_id: i32,
    pub credit_tmdb_id: String,
    pub person_tmdb_id: i32,
    pub name: String,
    /// `cast` or `crew`.
    pub kind: String,
    pub character: Option<String>,
    pub department: Option<String>,
    pub job: Option<String>,
    pub credit_order: i32,
    pub headshot_url: Option<String>,
}

/// A credit as TMDB gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewMovieCredit {
    pub credit_tmdb_id: String,
    pub person_tmdb_id: i32,
    pub name: String,
    pub kind: String,
    pub character: Option<String>,
    pub department: Option<String>,
    pub job: Option<String>,
    pub credit_order: i32,
    pub headshot_url: Option<String>,
}

/// Radarr's `UpdateCredits`: the movie's credits become `credits` (the
/// first of each `credit_tmdb_id`); a credit already stored keeps its id.
///
/// # Errors
/// The database's.
pub async fn replace_movie_credits(
    connection: &mut PgConnection,
    movie_id: i32,
    credits: &[NewMovieCredit],
) -> Result<(), sqlx::Error> {
    let mut seen = std::collections::HashSet::new();
    let credits: Vec<&NewMovieCredit> = credits
        .iter()
        .filter(|credit| seen.insert(credit.credit_tmdb_id.as_str()))
        .collect();
    let ids: Vec<String> = credits.iter().map(|c| c.credit_tmdb_id.clone()).collect();
    sqlx::query!(
        "DELETE FROM movie_credits WHERE movie_id = $1 AND NOT (credit_tmdb_id = ANY($2))",
        movie_id,
        &ids
    )
    .execute(&mut *connection)
    .await?;
    let column = |get: fn(&NewMovieCredit) -> Option<String>| -> Vec<Option<String>> {
        credits.iter().map(|credit| get(credit)).collect()
    };
    let people: Vec<i32> = credits.iter().map(|c| c.person_tmdb_id).collect();
    let names: Vec<String> = credits.iter().map(|c| c.name.clone()).collect();
    let kinds: Vec<String> = credits.iter().map(|c| c.kind.clone()).collect();
    let characters = column(|c| c.character.clone());
    let departments = column(|c| c.department.clone());
    let jobs = column(|c| c.job.clone());
    let orders: Vec<i32> = credits.iter().map(|c| c.credit_order).collect();
    let headshots = column(|c| c.headshot_url.clone());
    sqlx::query!(
        r#"
        INSERT INTO movie_credits (movie_id, credit_tmdb_id, person_tmdb_id, name, kind,
                                   character, department, job, credit_order, headshot_url)
        SELECT $1, *
        FROM unnest($2::text[], $3::int[], $4::text[], $5::text[], $6::text[], $7::text[],
                    $8::text[], $9::int[], $10::text[])
        ON CONFLICT (movie_id, credit_tmdb_id) DO UPDATE
        SET person_tmdb_id = excluded.person_tmdb_id,
            name = excluded.name,
            kind = excluded.kind,
            character = excluded.character,
            department = excluded.department,
            job = excluded.job,
            credit_order = excluded.credit_order,
            headshot_url = excluded.headshot_url
        "#,
        movie_id,
        &ids,
        &people,
        &names,
        &kinds,
        &characters as &[Option<String>],
        &departments as &[Option<String>],
        &jobs as &[Option<String>],
        &orders,
        &headshots as &[Option<String>],
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// The movie's credits, every movie's without one, by id (Radarr's
/// order).
///
/// # Errors
/// The database's.
pub async fn movie_credits(
    pool: &PgPool,
    movie_id: Option<i32>,
) -> Result<Vec<MovieCredit>, sqlx::Error> {
    sqlx::query_as!(
        MovieCredit,
        r#"
        SELECT id, movie_id, credit_tmdb_id, person_tmdb_id, name, kind, character, department,
               job, credit_order, headshot_url
        FROM movie_credits
        WHERE $1::int IS NULL OR movie_id = $1
        ORDER BY id
        "#,
        movie_id
    )
    .fetch_all(pool)
    .await
}

/// One credit.
///
/// # Errors
/// The database's.
pub async fn movie_credit(pool: &PgPool, id: i32) -> Result<Option<MovieCredit>, sqlx::Error> {
    sqlx::query_as!(
        MovieCredit,
        r#"
        SELECT id, movie_id, credit_tmdb_id, person_tmdb_id, name, kind, character, department,
               job, credit_order, headshot_url
        FROM movie_credits
        WHERE id = $1
        "#,
        id
    )
    .fetch_optional(pool)
    .await
}
