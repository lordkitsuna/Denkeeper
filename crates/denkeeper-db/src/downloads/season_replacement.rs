//! Seasons moved onto their season pack (D257): the replacement written
//! before the pack is grabbed, with the single downloads it removes once
//! they have seeded.

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};

/// A replacement as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeasonReplacement {
    pub id: i32,
    pub series_id: i32,
    pub season_number: i32,
    /// `grabbing`, `grabbed`, `imported` or `failed`.
    pub state: String,
    /// `automatic` or `manual`.
    pub started_by: String,
    pub release_title: String,
    pub download_id: Option<String>,
    pub message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A single download a replacement waits to remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacedSingle {
    pub replacement_id: i32,
    pub tracked_download_id: i32,
    pub download_id: String,
    pub title: String,
    pub indexer: Option<String>,
    /// The client no longer lists it.
    pub gone: bool,
}

/// Starts a replacement of `series_id`'s season `season` by
/// `release_title`, in `connection`'s transaction: the row, and each
/// torrent the season's files came from that its client still holds.
/// `None` when one is already under way for the season.
///
/// # Errors
/// The database's.
pub async fn start_season_replacement(
    connection: &mut PgConnection,
    series_id: i32,
    season: i32,
    started_by: &str,
    release_title: &str,
) -> Result<Option<i32>, sqlx::Error> {
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO season_replacements (series_id, season_number, started_by, release_title)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (series_id, season_number) WHERE state IN ('grabbing', 'grabbed') DO NOTHING
        RETURNING id
        "#,
        series_id,
        season,
        started_by,
        release_title,
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some(id) = id else {
        return Ok(None);
    };
    sqlx::query!(
        r#"
        INSERT INTO season_replacement_downloads (replacement_id, tracked_download_id)
        SELECT DISTINCT $1::integer, t.id
        FROM episodes e
        JOIN download_files f ON f.episode_file_id = e.episode_file_id
        JOIN tracked_downloads t ON t.id = f.tracked_download_id
        WHERE e.series_id = $2 AND e.display_season_number = $3
          AND t.protocol = 'torrent' AND t.gone_at IS NULL
        "#,
        id,
        series_id,
        season,
    )
    .execute(&mut *connection)
    .await?;
    Ok(Some(id))
}

/// The grab was answered: the pack is `download_id` in its client.
///
/// # Errors
/// The database's.
pub async fn set_season_replacement_grabbed(
    pool: &PgPool,
    id: i32,
    download_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE season_replacements
        SET state = 'grabbed', download_id = $2, updated_at = now()
        WHERE id = $1 AND state = 'grabbing'
        "#,
        id,
        download_id,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The replacement didn't happen, with why. A replacement already
/// imported stays so.
///
/// # Errors
/// The database's.
pub async fn set_season_replacement_failed(
    pool: &PgPool,
    id: i32,
    message: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE season_replacements SET state = 'failed', message = $2, updated_at = now()
        WHERE id = $1 AND state IN ('grabbing', 'grabbed')
        "#,
        id,
        message,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The grabbed replacement of `series_id` whose pack is `download_id`
/// (any case, as torrent hashes differ between clients).
///
/// # Errors
/// The database's.
pub async fn grabbed_season_replacement(
    pool: &PgPool,
    series_id: i32,
    download_id: &str,
) -> Result<Option<SeasonReplacement>, sqlx::Error> {
    sqlx::query_as!(
        SeasonReplacement,
        r#"
        SELECT id, series_id, season_number, state, started_by, release_title, download_id,
               message, created_at, updated_at
        FROM season_replacements
        WHERE series_id = $1 AND state = 'grabbed' AND upper(download_id) = upper($2)
        "#,
        series_id,
        download_id,
    )
    .fetch_optional(pool)
    .await
}

/// A grabbed replacement and where its pack's download stands.
#[derive(Debug, Clone)]
pub struct GrabbedPack {
    pub replacement_id: i32,
    /// The pack's tracked download's state, `None` when none is tracked.
    pub state: Option<String>,
    pub gone: bool,
    /// When the replacement was grabbed.
    pub grabbed_at: DateTime<Utc>,
}

/// Every grabbed replacement with its pack's tracked downloads (one row
/// per client tracking it, or one without when none does).
///
/// # Errors
/// The database's.
pub async fn grabbed_packs(pool: &PgPool) -> Result<Vec<GrabbedPack>, sqlx::Error> {
    sqlx::query_as!(
        GrabbedPack,
        r#"
        SELECT r.id AS replacement_id, t.state AS "state?",
               (t.gone_at IS NOT NULL) AS "gone!", r.updated_at AS grabbed_at
        FROM season_replacements r
        LEFT JOIN tracked_downloads t
               ON t.series_id = r.series_id AND upper(t.download_id) = upper(r.download_id)
        WHERE r.state = 'grabbed'
        ORDER BY r.id
        "#,
    )
    .fetch_all(pool)
    .await
}

/// The pack replaced the season's files.
///
/// # Errors
/// The database's.
pub async fn set_season_replacement_imported(pool: &PgPool, id: i32) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE season_replacements SET state = 'imported', message = NULL, updated_at = now()
        WHERE id = $1 AND state = 'grabbed'
        "#,
        id,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// `series_id`'s latest replacement of season `season`, if any.
///
/// # Errors
/// The database's.
pub async fn latest_season_replacement(
    pool: &PgPool,
    series_id: i32,
    season: i32,
) -> Result<Option<SeasonReplacement>, sqlx::Error> {
    sqlx::query_as!(
        SeasonReplacement,
        r#"
        SELECT id, series_id, season_number, state, started_by, release_title, download_id,
               message, created_at, updated_at
        FROM season_replacements
        WHERE series_id = $1 AND season_number = $2
        ORDER BY id DESC LIMIT 1
        "#,
        series_id,
        season,
    )
    .fetch_optional(pool)
    .await
}

/// The replacements still grabbing after `before`: their grab never
/// answered (the process stopped while it ran).
///
/// # Errors
/// The database's.
pub async fn stale_season_replacements(
    pool: &PgPool,
    before: DateTime<Utc>,
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM season_replacements WHERE state = 'grabbing' AND updated_at < $1",
        before,
    )
    .fetch_all(pool)
    .await
}

/// The single downloads of client `download_client_id` that imported
/// replacements still wait to remove: not the pack itself, and none a
/// library file still comes from (a file the pack didn't replace keeps
/// its single, D260).
///
/// # Errors
/// The database's.
pub async fn replaced_singles_of_client(
    pool: &PgPool,
    download_client_id: i32,
) -> Result<Vec<ReplacedSingle>, sqlx::Error> {
    sqlx::query_as!(
        ReplacedSingle,
        r#"
        SELECT d.replacement_id, d.tracked_download_id, t.download_id, t.title, t.indexer,
               (t.gone_at IS NOT NULL) AS "gone!"
        FROM season_replacement_downloads d
        JOIN season_replacements r ON r.id = d.replacement_id
        JOIN tracked_downloads t ON t.id = d.tracked_download_id
        WHERE r.state = 'imported' AND d.removed_at IS NULL AND t.download_client_id = $1
          AND upper(t.download_id) IS DISTINCT FROM upper(r.download_id)
          AND NOT EXISTS (
                SELECT 1 FROM download_files f
                WHERE f.tracked_download_id = t.id
                  AND (f.episode_file_id IS NOT NULL OR f.episode_version_file_id IS NOT NULL))
        ORDER BY d.replacement_id, d.tracked_download_id
        "#,
        download_client_id,
    )
    .fetch_all(pool)
    .await
}

/// The replacement's single downloads, removed or not: (tracked download,
/// removed at).
///
/// # Errors
/// The database's.
pub async fn replacement_singles(
    pool: &PgPool,
    replacement_id: i32,
) -> Result<Vec<(i32, Option<DateTime<Utc>>)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT tracked_download_id, removed_at FROM season_replacement_downloads
        WHERE replacement_id = $1 ORDER BY tracked_download_id
        "#,
        replacement_id,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.tracked_download_id, row.removed_at))
        .collect())
}

/// The single was removed from its client, or found gone.
///
/// # Errors
/// The database's.
pub async fn set_replaced_single_removed(
    pool: &PgPool,
    replacement_id: i32,
    tracked_download_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE season_replacement_downloads SET removed_at = now()
        WHERE replacement_id = $1 AND tracked_download_id = $2 AND removed_at IS NULL
        "#,
        replacement_id,
        tracked_download_id,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A season that lacks monitored episodes, all of it aired, some of it
/// on disk: what the automatic fill (D257) looks for a season pack for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeasonGap {
    pub series_id: i32,
    /// Displayed numbering; never the specials.
    pub season_number: i32,
    /// The monitored episodes without a file, in order.
    pub missing: Vec<i32>,
    /// When the last of them aired.
    pub last_missing_aired: DateTime<Utc>,
}

/// The seasons of monitored series, monitored themselves, whose every
/// episode has aired, with at least one file and at least one monitored
/// episode without: none of the missing episodes in the queue, no
/// replacement under way, imported (a season is moved once: a pack that
/// left an episode missing isn't grabbed again, D260) or failed in the
/// last day, and not searched
/// for a pack since `searched_before`.
///
/// # Errors
/// The database's.
pub async fn season_gaps(
    pool: &PgPool,
    searched_before: DateTime<Utc>,
) -> Result<Vec<SeasonGap>, sqlx::Error> {
    sqlx::query_as!(
        SeasonGap,
        r#"
        WITH gaps AS (
            SELECT e.series_id, e.display_season_number AS season_number,
                   array_agg(e.id ORDER BY e.display_episode_number)
                       FILTER (WHERE e.episode_file_id IS NULL AND e.monitored) AS missing,
                   max(e.aired_at)
                       FILTER (WHERE e.episode_file_id IS NULL AND e.monitored) AS last_missing_aired
            FROM episodes e
            JOIN series s ON s.id = e.series_id AND s.monitored
            JOIN orderings o ON o.series_id = e.series_id AND o.is_display
            JOIN ordering_seasons os ON os.ordering_id = o.id
                 AND os.season_number = e.display_season_number AND os.monitored
            WHERE e.display_season_number > 0
            GROUP BY e.series_id, e.display_season_number
            HAVING count(*) FILTER (WHERE e.episode_file_id IS NULL AND e.monitored) > 0
               AND count(*) FILTER (WHERE e.episode_file_id IS NOT NULL) > 0
               AND bool_and(e.aired_at IS NOT NULL AND e.aired_at <= now())
        )
        SELECT g.series_id AS "series_id!", g.season_number AS "season_number!",
               g.missing AS "missing!", g.last_missing_aired AS "last_missing_aired!"
        FROM gaps g
        WHERE NOT EXISTS (
                SELECT 1 FROM season_replacements r
                WHERE r.series_id = g.series_id AND r.season_number = g.season_number
                  AND (r.state IN ('grabbing', 'grabbed', 'imported')
                       OR (r.state = 'failed' AND r.updated_at > now() - interval '1 day')))
          AND NOT EXISTS (
                SELECT 1 FROM tracked_download_episodes te
                JOIN tracked_downloads t ON t.id = te.tracked_download_id
                WHERE te.episode_id = ANY (g.missing) AND t.gone_at IS NULL
                  AND t.state NOT IN ('imported', 'failed', 'ignored'))
          AND NOT EXISTS (
                SELECT 1 FROM season_pack_searches p
                WHERE p.series_id = g.series_id AND p.season_number = g.season_number
                  AND p.searched_at >= $1)
        ORDER BY g.series_id, g.season_number
        "#,
        searched_before,
    )
    .fetch_all(pool)
    .await
}

/// Season `season` of `series_id` was searched for its pack now.
///
/// # Errors
/// The database's.
pub async fn record_season_pack_search(
    pool: &PgPool,
    series_id: i32,
    season: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        INSERT INTO season_pack_searches (series_id, season_number) VALUES ($1, $2)
        ON CONFLICT (series_id, season_number) DO UPDATE SET searched_at = now()
        "#,
        series_id,
        season,
    )
    .execute(pool)
    .await?;
    Ok(())
}
