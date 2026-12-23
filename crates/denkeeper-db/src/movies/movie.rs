//! `movies` rows: TMDB's metadata cached beside the user's settings.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

/// What a refresh writes: everything TMDB says about a movie.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MovieMetadata {
    pub tmdb_id: i32,
    pub imdb_id: Option<String>,
    pub title: String,
    pub original_title: Option<String>,
    pub sort_title: String,
    /// Upstream's `CleanTitle`, for matching release names.
    pub clean_title: String,
    pub clean_original_title: Option<String>,
    /// API v3 `MovieStatusType`: `tba`, `announced`, `inCinemas`,
    /// `released` or `deleted`.
    pub status: String,
    pub overview: Option<String>,
    /// 0 when TMDB has no release date.
    pub year: i32,
    pub secondary_year: Option<i32>,
    pub in_cinemas: Option<DateTime<Utc>>,
    pub physical_release: Option<DateTime<Utc>>,
    pub digital_release: Option<DateTime<Utc>>,
    /// Minutes.
    pub runtime: i32,
    pub certification: Option<String>,
    pub studio: Option<String>,
    pub website: Option<String>,
    pub youtube_trailer_id: Option<String>,
    pub genres: Vec<String>,
    pub keywords: Vec<String>,
    /// ISO 639-1.
    pub original_language: Option<String>,
    /// API v3 `MediaCover` objects.
    pub images: Value,
    /// API v3 `Ratings`.
    pub ratings: Value,
    pub popularity: f32,
    pub collection_tmdb_id: Option<i32>,
    pub collection_title: Option<String>,
    /// TMDB's titles in other countries, with their clean forms.
    pub alternative_titles: Vec<(String, String)>,
    /// TMDB's titles in other languages (D127).
    pub translations: Vec<MovieTranslation>,
}

/// Radarr's `MovieTranslation`: a title, and its overview, in a language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieTranslation {
    pub title: String,
    /// `CleanMovieTitle` of the title; never empty.
    pub clean_title: String,
    pub overview: Option<String>,
    /// A Radarr language id; 0 (Unknown) for codes its table lacks.
    pub language_id: i32,
}

/// A movie being added.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMovie {
    pub metadata: MovieMetadata,
    pub title_slug: String,
    /// Absolute folder of the movie on disk.
    pub path: String,
    pub monitored: bool,
    /// As [`MovieMetadata::status`], `deleted` excepted.
    pub minimum_availability: String,
    pub quality_profile_id: i32,
    pub tags: Vec<i32>,
    /// Upstream's `AddMovieOptions`, kept until the search after adding.
    pub add_options: Option<Value>,
}

/// A row of `movies` with its tags.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieRow {
    pub id: i32,
    pub tmdb_id: i32,
    pub imdb_id: Option<String>,
    pub title: String,
    pub original_title: Option<String>,
    pub sort_title: String,
    pub clean_title: String,
    pub clean_original_title: Option<String>,
    pub title_slug: String,
    pub status: String,
    pub overview: Option<String>,
    pub year: i32,
    pub secondary_year: Option<i32>,
    pub in_cinemas: Option<DateTime<Utc>>,
    pub physical_release: Option<DateTime<Utc>>,
    pub digital_release: Option<DateTime<Utc>>,
    pub runtime: i32,
    pub certification: Option<String>,
    pub studio: Option<String>,
    pub website: Option<String>,
    pub youtube_trailer_id: Option<String>,
    pub genres: Vec<String>,
    pub keywords: Vec<String>,
    pub original_language: Option<String>,
    pub images: Value,
    pub ratings: Value,
    pub popularity: f32,
    pub collection_tmdb_id: Option<i32>,
    pub collection_title: Option<String>,
    pub last_refreshed: Option<DateTime<Utc>>,
    pub path: String,
    pub monitored: bool,
    pub minimum_availability: String,
    pub quality_profile_id: i32,
    pub added: DateTime<Utc>,
    pub last_search_time: Option<DateTime<Utc>>,
    pub add_options: Option<Value>,
    pub tags: Vec<i32>,
}

/// Adds a movie with its tags and alternative titles; returns its id.
pub async fn insert_movie(
    connection: &mut PgConnection,
    new: &NewMovie,
) -> Result<i32, sqlx::Error> {
    let meta = &new.metadata;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path, monitored,
                            minimum_availability, quality_profile_id, add_options)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
        RETURNING id
        "#,
        meta.tmdb_id,
        meta.title,
        meta.sort_title,
        meta.clean_title,
        new.title_slug,
        new.path,
        new.monitored,
        new.minimum_availability,
        new.quality_profile_id,
        new.add_options,
    )
    .fetch_one(&mut *connection)
    .await?;
    write_metadata(connection, id, meta, false).await?;
    sqlx::query!(
        "INSERT INTO movie_tags (movie_id, tag_id) SELECT $1, unnest($2::integer[]) ON CONFLICT DO NOTHING",
        id,
        &new.tags,
    )
    .execute(&mut *connection)
    .await?;
    Ok(id)
}

/// Writes refreshed metadata and stamps `last_refreshed`; `false` if the
/// movie is gone. TMDB's alternative titles are replaced; the user's stay.
pub async fn update_movie_metadata(
    connection: &mut PgConnection,
    movie_id: i32,
    metadata: &MovieMetadata,
) -> Result<bool, sqlx::Error> {
    write_metadata(connection, movie_id, metadata, true).await
}

async fn write_metadata(
    connection: &mut PgConnection,
    movie_id: i32,
    meta: &MovieMetadata,
    refreshed: bool,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        UPDATE movies SET
            imdb_id = $2, title = COALESCE(title_choice, $3),
            tmdb_title = CASE WHEN title_choice IS NULL THEN NULL ELSE $3 END,
            original_title = $4, sort_title = $5, clean_title = $6,
            clean_original_title = $7, status = $8, overview = $9, year = $10, secondary_year = $11,
            in_cinemas = $12, physical_release = $13, digital_release = $14, runtime = $15,
            certification = $16, studio = $17, website = $18, youtube_trailer_id = $19,
            genres = $20, keywords = $21, original_language = $22, images = $23, ratings = $24,
            popularity = $25, collection_tmdb_id = $26, collection_title = $27,
            last_refreshed = CASE WHEN $28 THEN now() ELSE last_refreshed END
        WHERE id = $1
        "#,
        movie_id,
        meta.imdb_id,
        meta.title,
        meta.original_title,
        meta.sort_title,
        meta.clean_title,
        meta.clean_original_title,
        meta.status,
        meta.overview,
        meta.year,
        meta.secondary_year,
        meta.in_cinemas,
        meta.physical_release,
        meta.digital_release,
        meta.runtime,
        meta.certification,
        meta.studio,
        meta.website,
        meta.youtube_trailer_id,
        &meta.genres,
        &meta.keywords,
        meta.original_language,
        meta.images,
        meta.ratings,
        meta.popularity,
        meta.collection_tmdb_id,
        meta.collection_title,
        refreshed,
    )
    .execute(&mut *connection)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    let (titles, clean): (Vec<String>, Vec<String>) =
        meta.alternative_titles.iter().cloned().unzip();
    sqlx::query!(
        "DELETE FROM movie_alternative_titles WHERE movie_id = $1 AND source_type = 'tmdb'",
        movie_id,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        INSERT INTO movie_alternative_titles (movie_id, title, clean_title)
        SELECT $1, title, clean FROM unnest($2::text[], $3::text[]) AS t (title, clean)
        WHERE clean <> ''
        ON CONFLICT (movie_id, clean_title) DO NOTHING
        "#,
        movie_id,
        &titles,
        &clean,
    )
    .execute(&mut *connection)
    .await?;
    write_translations(connection, movie_id, &meta.translations).await?;
    Ok(true)
}

/// The translations of these movies, by movie id then language and title.
///
/// # Errors
/// The database's.
pub async fn translations(
    pool: &PgPool,
    movie_ids: &[i32],
) -> Result<Vec<(i32, MovieTranslation)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT movie_id, title, clean_title, overview, language_id
        FROM movie_translations WHERE movie_id = ANY($1)
        ORDER BY movie_id, language_id, title
        "#,
        movie_ids,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            (
                row.movie_id,
                MovieTranslation {
                    title: row.title,
                    clean_title: row.clean_title,
                    overview: row.overview,
                    language_id: row.language_id,
                },
            )
        })
        .collect())
}

/// Replaces the movie's translations with `translations` (D127).
async fn write_translations(
    connection: &mut PgConnection,
    movie_id: i32,
    translations: &[MovieTranslation],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM movie_translations WHERE movie_id = $1",
        movie_id
    )
    .execute(&mut *connection)
    .await?;
    let titles: Vec<&str> = translations.iter().map(|t| t.title.as_str()).collect();
    let clean: Vec<&str> = translations
        .iter()
        .map(|t| t.clean_title.as_str())
        .collect();
    let overviews: Vec<Option<&str>> = translations.iter().map(|t| t.overview.as_deref()).collect();
    let languages: Vec<i32> = translations.iter().map(|t| t.language_id).collect();
    sqlx::query!(
        r#"
        INSERT INTO movie_translations (movie_id, title, clean_title, overview, language_id)
        SELECT $1, title, clean, overview, language
        FROM unnest($2::text[], $3::text[], $4::text[], $5::int[])
            AS t (title, clean, overview, language)
        WHERE title <> '' AND clean <> ''
        ON CONFLICT (movie_id, language_id, clean_title) DO NOTHING
        "#,
        movie_id,
        &titles as &[&str],
        &clean as &[&str],
        &overviews as &[Option<&str>],
        &languages,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

macro_rules! movie_rows {
    ($condition:literal, $($argument:expr),*) => {
        sqlx::query_as!(
            MovieRow,
            r#"
            SELECT m.id, m.tmdb_id, m.imdb_id, m.title, m.original_title, m.sort_title,
                   m.clean_title, m.clean_original_title, m.title_slug, m.status, m.overview,
                   m.year, m.secondary_year, m.in_cinemas, m.physical_release, m.digital_release,
                   m.runtime, m.certification, m.studio, m.website, m.youtube_trailer_id,
                   m.genres, m.keywords, m.original_language, m.images, m.ratings, m.popularity,
                   m.collection_tmdb_id, m.collection_title, m.last_refreshed, m.path,
                   m.monitored, m.minimum_availability, m.quality_profile_id, m.added,
                   m.last_search_time, m.add_options,
                   array(SELECT t.tag_id FROM movie_tags t WHERE t.movie_id = m.id
                         ORDER BY t.tag_id) AS "tags!"
            FROM movies m
            "# + $condition,
            $($argument),*
        )
    };
}

/// Every movie, by sort title.
pub async fn movies(pool: &PgPool) -> Result<Vec<MovieRow>, sqlx::Error> {
    movie_rows!("ORDER BY m.sort_title, m.id",)
        .fetch_all(pool)
        .await
}

/// The movies, monitored ones unless `unmonitored`, with a cinema,
/// physical or digital release from `start` to `end` (both included), by
/// sort title: the calendar's, filtered here rather than over every row.
pub async fn movies_released_between(
    pool: &PgPool,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    unmonitored: bool,
) -> Result<Vec<MovieRow>, sqlx::Error> {
    movie_rows!(
        "WHERE ($3 OR m.monitored)
           AND (m.in_cinemas BETWEEN $1 AND $2
                OR m.physical_release BETWEEN $1 AND $2
                OR m.digital_release BETWEEN $1 AND $2)
         ORDER BY m.sort_title, m.id",
        start,
        end,
        unmonitored
    )
    .fetch_all(pool)
    .await
}

/// The movies monitored or not as `monitored` says, with or without a
/// file as `with_file` says, by sort title (Wanted's lists start here).
pub async fn movies_by_file(
    pool: &PgPool,
    monitored: bool,
    with_file: bool,
) -> Result<Vec<MovieRow>, sqlx::Error> {
    movie_rows!(
        "WHERE m.monitored = $1
           AND EXISTS (SELECT 1 FROM movie_files f WHERE f.movie_id = m.id) = $2
         ORDER BY m.sort_title, m.id",
        monitored,
        with_file
    )
    .fetch_all(pool)
    .await
}

/// Movies TMDB no longer has (`status` deleted), for health: title and
/// TMDB id, by sort title.
pub async fn removed_movies(pool: &PgPool) -> Result<Vec<(String, i32)>, sqlx::Error> {
    Ok(sqlx::query!(
        "SELECT title, tmdb_id FROM movies WHERE status = 'deleted' ORDER BY sort_title, id"
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|row| (row.title, row.tmdb_id))
    .collect())
}

/// The movies of `ids` (unknown ones left out), by id: one query for the
/// rows of many.
pub async fn movies_by_ids(pool: &PgPool, ids: &[i32]) -> Result<Vec<MovieRow>, sqlx::Error> {
    movie_rows!("WHERE m.id = ANY($1) ORDER BY m.id", ids)
        .fetch_all(pool)
        .await
}

pub async fn movie(pool: &PgPool, id: i32) -> Result<Option<MovieRow>, sqlx::Error> {
    movie_rows!("WHERE m.id = $1", id)
        .fetch_optional(pool)
        .await
}

pub async fn movie_by_tmdb_id(
    pool: &PgPool,
    tmdb_id: i32,
) -> Result<Option<MovieRow>, sqlx::Error> {
    movie_rows!("WHERE m.tmdb_id = $1", tmdb_id)
        .fetch_optional(pool)
        .await
}

/// The movie whose `title_slug` is `slug` (unique).
pub async fn movie_by_slug(pool: &PgPool, slug: &str) -> Result<Option<MovieRow>, sqlx::Error> {
    movie_rows!("WHERE m.title_slug = $1", slug)
        .fetch_optional(pool)
        .await
}

/// The titles a movie can go by (D191): TMDB's, the one chosen if any,
/// and the others (its original title, then its alternative titles).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleChoices {
    pub tmdb_title: String,
    pub chosen: Option<String>,
    /// Without TMDB's title, each once.
    pub others: Vec<String>,
}

/// A movie's [`TitleChoices`]; `None` for an unknown movie.
pub async fn title_choices(
    pool: &PgPool,
    movie_id: i32,
) -> Result<Option<TitleChoices>, sqlx::Error> {
    let Some(row) = sqlx::query!(
        r#"
        SELECT COALESCE(m.tmdb_title, m.title) AS "tmdb_title!", m.title_choice, m.original_title,
               array(SELECT a.title FROM movie_alternative_titles a
                     WHERE a.movie_id = m.id ORDER BY a.id) AS "alternatives!"
        FROM movies m WHERE m.id = $1
        "#,
        movie_id,
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let mut others: Vec<String> = Vec::new();
    for title in row.original_title.into_iter().chain(row.alternatives) {
        if title != row.tmdb_title && !others.contains(&title) {
            others.push(title);
        }
    }
    Ok(Some(TitleChoices {
        tmdb_title: row.tmdb_title,
        chosen: row.title_choice,
        others,
    }))
}

/// Has the movie go by `choice` (D191; Radarr #1447), or by TMDB's
/// title again with `None`; refreshes keep the choice. Only its original
/// title or one of its alternative titles may be chosen: `false` for any
/// other, and for an unknown movie.
pub async fn set_title_choice(
    pool: &PgPool,
    movie_id: i32,
    choice: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        UPDATE movies SET
            title_choice = $2,
            tmdb_title = CASE WHEN $2::text IS NULL THEN NULL ELSE COALESCE(tmdb_title, title) END,
            title = COALESCE($2, tmdb_title, title)
        WHERE id = $1
          AND ($2::text IS NULL OR $2 = original_title
               OR EXISTS (SELECT 1 FROM movie_alternative_titles a
                          WHERE a.movie_id = $1 AND a.title = $2))
        "#,
        movie_id,
        choice,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Alternative titles of the movies, as `(movie id, title id, title,
/// clean title, source type)`, by movie and title.
pub async fn alternative_titles(
    pool: &PgPool,
    movie_ids: &[i32],
) -> Result<Vec<(i32, i32, String, String, String)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT movie_id, id, title, clean_title, source_type
        FROM movie_alternative_titles WHERE movie_id = ANY($1)
        ORDER BY movie_id, id
        "#,
        movie_ids,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            (
                row.movie_id,
                row.id,
                row.title,
                row.clean_title,
                row.source_type,
            )
        })
        .collect())
}

/// One alternative title by id, as `(movie id, title id, title, clean
/// title, source type)`.
pub async fn alternative_title(
    pool: &PgPool,
    id: i32,
) -> Result<Option<(i32, i32, String, String, String)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT movie_id, id, title, clean_title, source_type
         FROM movie_alternative_titles WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| {
        (
            row.movie_id,
            row.id,
            row.title,
            row.clean_title,
            row.source_type,
        )
    }))
}

/// The settings a movie edit changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieSettings {
    pub monitored: bool,
    pub minimum_availability: String,
    pub quality_profile_id: i32,
    pub path: String,
    pub tags: Vec<i32>,
}

/// Writes a movie's settings and replaces its tags, in one transaction;
/// `false` if the movie is gone.
pub async fn update_movie_settings(
    connection: &mut PgConnection,
    id: i32,
    settings: &MovieSettings,
) -> Result<bool, sqlx::Error> {
    let mut transaction = sqlx::Connection::begin(connection).await?;
    let done = sqlx::query!(
        r#"
        UPDATE movies SET monitored = $2, minimum_availability = $3, quality_profile_id = $4,
                          path = $5
        WHERE id = $1
        "#,
        id,
        settings.monitored,
        settings.minimum_availability,
        settings.quality_profile_id,
        settings.path,
    )
    .execute(&mut *transaction)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "DELETE FROM movie_tags WHERE movie_id = $1 AND NOT (tag_id = ANY($2))",
        id,
        &settings.tags,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!(
        "INSERT INTO movie_tags (movie_id, tag_id) SELECT $1, unnest($2::integer[]) ON CONFLICT DO NOTHING",
        id,
        &settings.tags,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(true)
}

/// Sets a movie's status alone (TMDB no longer knows it: `deleted`).
pub async fn set_movie_status(pool: &PgPool, id: i32, status: &str) -> Result<(), sqlx::Error> {
    sqlx::query!("UPDATE movies SET status = $2 WHERE id = $1", id, status)
        .execute(pool)
        .await?;
    Ok(())
}

/// The movie's path and the move in progress (`pending_path`), read under
/// a lock on the row, so a second move waits for the first's decision.
pub async fn movie_path_for_move(
    connection: &mut PgConnection,
    movie_id: i32,
) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT path, pending_path FROM movies WHERE id = $1 FOR UPDATE",
        movie_id
    )
    .fetch_optional(&mut *connection)
    .await?;
    Ok(row.map(|row| (row.path, row.pending_path)))
}

/// Records where the movie is being moved (D145).
pub async fn set_movie_pending_path(
    connection: &mut PgConnection,
    movie_id: i32,
    pending_path: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE movies SET pending_path = $2 WHERE id = $1",
        movie_id,
        pending_path
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Ends a move: the movie's path becomes `path` (the new folder, or the
/// old one when the move failed; Radarr's `RevertPath`) and nothing is
/// pending. `false` when the movie is gone.
pub async fn finish_movie_move(
    pool: &PgPool,
    movie_id: i32,
    path: &str,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE movies SET path = $2, pending_path = NULL WHERE id = $1",
        movie_id,
        path
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Sets whether a movie is monitored, alone (Radarr's unmonitoring of a
/// movie whose file went missing).
pub async fn set_movie_monitored(
    executor: impl sqlx::PgExecutor<'_>,
    id: i32,
    monitored: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE movies SET monitored = $2 WHERE id = $1",
        id,
        monitored
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// Records when a movie's indexers were last searched (Radarr's
/// `UpdateLastSearchTime`).
pub async fn set_movie_last_search_time(
    pool: &PgPool,
    id: i32,
    at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE movies SET last_search_time = $2 WHERE id = $1",
        id,
        at
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Sets when a movie was added: an import keeps the other library's
/// date (D176).
pub async fn set_movie_added(
    executor: impl sqlx::PgExecutor<'_>,
    id: i32,
    added: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!("UPDATE movies SET added = $2 WHERE id = $1", id, added)
        .execute(executor)
        .await?;
    Ok(())
}

/// Clears a movie's add options and returns what they were: `None` when
/// it had none (Radarr's `RemoveAddOptions` after the post-add actions).
/// Run in the transaction that queues those actions, so they happen once.
pub async fn take_movie_add_options(
    connection: &mut PgConnection,
    id: i32,
) -> Result<Option<Value>, sqlx::Error> {
    let taken = sqlx::query_scalar!(
        r#"UPDATE movies m SET add_options = NULL
           FROM (SELECT id, add_options FROM movies WHERE id = $1 FOR UPDATE) old
           WHERE m.id = old.id AND old.add_options IS NOT NULL
           RETURNING old.add_options AS "add_options!""#,
        id
    )
    .fetch_optional(connection)
    .await?;
    Ok(taken)
}

/// Deletes a movie (its tags and titles go with it); `false` if it was gone.
pub async fn delete_movie(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    delete_movie_in(&mut connection, id).await
}

/// [`delete_movie`] on a connection, in the caller's transaction.
pub async fn delete_movie_in(connection: &mut PgConnection, id: i32) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!("DELETE FROM movies WHERE id = $1", id)
        .execute(connection)
        .await?;
    Ok(done.rows_affected() > 0)
}
