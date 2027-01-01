//! Episodes: content without numbers, read through the display ordering (D14).

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewEpisode {
    pub title: Option<String>,
    pub overview: Option<String>,
    pub air_date: Option<NaiveDate>,
    pub air_date_utc: Option<DateTime<Utc>>,
    /// Minutes.
    pub runtime: Option<i32>,
    /// `series`, `season` or `midseason`.
    pub finale_type: Option<String>,
    /// API v5 `MediaCover`s (D73).
    pub images: Vec<serde_json::Value>,
    /// API v5 `Ratings`.
    pub ratings: Option<serde_json::Value>,
}

/// An episode as the API shows it: numbers from the series' display ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayedEpisode {
    pub id: i32,
    pub series_id: i32,
    pub title: Option<String>,
    pub air_date: Option<NaiveDate>,
    pub air_date_utc: Option<DateTime<Utc>>,
    pub runtime: Option<i32>,
    pub monitored: bool,
    /// `None` when the display ordering doesn't list the episode. When it lists
    /// several pieces of it, the first piece's numbers.
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
    /// From an absolute ordering when the series has one, else the display
    /// one (as `EpisodeView`).
    pub absolute_number: Option<i32>,
    /// The file holding the episode (or its first piece), if any.
    pub episode_file_id: Option<i32>,
}

/// Adds an episode to a series; returns its id.
pub async fn insert_episode(
    connection: &mut PgConnection,
    series_id: i32,
    new: &NewEpisode,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO episodes (series_id, title, overview, air_date, air_date_utc, runtime,
                              finale_type, images, ratings)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id
        "#,
        series_id,
        new.title,
        new.overview,
        new.air_date,
        new.air_date_utc,
        new.runtime,
        new.finale_type,
        serde_json::Value::Array(new.images.clone()),
        new.ratings,
    )
    .fetch_one(connection)
    .await
}

/// Records a provider's id for an episode (`tmdb`, `tvdb` or `imdb`),
/// replacing any earlier one from that provider.
pub async fn set_episode_external_id(
    connection: &mut PgConnection,
    episode_id: i32,
    provider: &str,
    external_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        INSERT INTO episode_external_ids (episode_id, provider, external_id) VALUES ($1, $2, $3)
        ON CONFLICT (episode_id, provider) DO UPDATE SET external_id = EXCLUDED.external_id
        "#,
        episode_id,
        provider,
        external_id,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// A series' episodes in display order. Episodes the display ordering doesn't
/// list come last, by id.
pub async fn displayed_episodes(
    pool: &PgPool,
    series_id: i32,
) -> Result<Vec<DisplayedEpisode>, sqlx::Error> {
    sqlx::query_as!(
        DisplayedEpisode,
        r#"
        SELECT e.id, e.series_id, e.title, e.air_date, e.air_date_utc, e.runtime, e.monitored,
               e.display_season_number AS season_number,
               e.display_episode_number AS episode_number,
               e.display_absolute_number AS absolute_number,
               e.episode_file_id
        FROM episodes e
        WHERE e.series_id = $1
        ORDER BY e.display_season_number NULLS LAST, e.display_episode_number NULLS LAST, e.id
        "#,
        series_id,
    )
    .fetch_all(pool)
    .await
}

/// The episodes an ordering numbers `season`×`episode`: none, one, or several
/// when the ordering merges episodes under one number.
pub async fn episodes_numbered(
    pool: &PgPool,
    ordering_id: i32,
    season: i32,
    episode: i32,
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT DISTINCT episode_id FROM ordering_entries
        WHERE ordering_id = $1 AND season_number = $2 AND episode_number = $3
        ORDER BY episode_id
        "#,
        ordering_id,
        season,
        episode,
    )
    .fetch_all(pool)
    .await
}

/// The series' episodes that `provider` knows, by that provider's id.
pub async fn episodes_by_external_id(
    connection: &mut PgConnection,
    series_id: i32,
    provider: &str,
) -> Result<HashMap<String, i32>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT x.external_id, e.id
        FROM episodes e JOIN episode_external_ids x ON x.episode_id = e.id AND x.provider = $2
        WHERE e.series_id = $1
        "#,
        series_id,
        provider,
    )
    .fetch_all(connection)
    .await?;
    let mut found = HashMap::with_capacity(rows.len());
    for row in rows {
        found.insert(row.external_id, row.id);
    }
    Ok(found)
}

/// A series' episode that TMDB knows, with its numbers in TMDB's aired
/// order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmdbEpisode {
    pub id: i32,
    pub tmdb_id: String,
    /// `None` when TMDB's aired order doesn't number the episode (it was
    /// kept for its file after TMDB dropped it).
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
}

/// The series' episodes with a TMDB id, by our id, each with its whole
/// (part 0) entry in the TMDB aired ordering if it has one. A refresh pairs
/// on those numbers an episode TMDB re-created under a new id.
pub async fn tmdb_episodes(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<Vec<TmdbEpisode>, sqlx::Error> {
    sqlx::query_as!(
        TmdbEpisode,
        r#"
        SELECT e.id AS "id!", x.external_id AS "tmdb_id!",
               aired.season_number AS "season_number?", aired.episode_number AS "episode_number?"
        FROM episodes e
        JOIN episode_external_ids x ON x.episode_id = e.id AND x.provider = 'tmdb'
        LEFT JOIN (
            SELECT n.episode_id, n.season_number, n.episode_number
            FROM ordering_entries n JOIN orderings o ON o.id = n.ordering_id
            WHERE o.series_id = $1 AND o.provider = 'tmdb' AND o.kind = 'official'
              AND o.provider_ref IS NULL AND n.part = 0
        ) aired ON aired.episode_id = e.id
        WHERE e.series_id = $1
        ORDER BY e.id
        "#,
        series_id,
    )
    .fetch_all(connection)
    .await
}

/// Overwrites the provider's fields of an episode; monitoring and search state
/// are the user's and stay.
pub async fn update_episode(
    connection: &mut PgConnection,
    episode_id: i32,
    new: &NewEpisode,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE episodes SET title = $2, overview = $3, air_date = $4, air_date_utc = $5,
                            runtime = $6, finale_type = $7, images = $8, ratings = $9
        WHERE id = $1
          -- Unchanged, not rewritten (D264): a refresh would make a new
          -- row version of every episode.
          AND (title, overview, air_date, air_date_utc, runtime, finale_type, images, ratings)
              IS DISTINCT FROM ($2, $3, $4, $5, $6, $7, $8, $9)
        "#,
        episode_id,
        new.title,
        new.overview,
        new.air_date,
        new.air_date_utc,
        new.runtime,
        new.finale_type,
        serde_json::Value::Array(new.images.clone()),
        new.ratings,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Deletes those of `episode_ids` that no file (a version's included,
/// D186) holds; returns the ids deleted.
/// The others stay (D8, D13: never lose track of a file's episode).
pub async fn delete_episodes_without_files(
    connection: &mut PgConnection,
    episode_ids: &[i32],
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        DELETE FROM episodes e
        WHERE e.id = ANY($1)
          AND NOT EXISTS (SELECT 1 FROM episode_file_coverage c WHERE c.episode_id = e.id)
          AND NOT EXISTS (SELECT 1 FROM episode_version_file_coverage v
                          WHERE v.episode_id = e.id)
        RETURNING e.id
        "#,
        episode_ids,
    )
    .fetch_all(connection)
    .await
}
