//! Stalled downloads (D187): tracked downloads that stopped moving, made
//! `failedPending` so each library's failed download handling fails,
//! blocklists, removes and replaces them.

use sqlx::PgPool;

/// How long a download may stand still before it is failed, in minutes;
/// 0 when stalled downloads are left alone.
pub async fn stalled_download_minutes(pool: &PgPool) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!("SELECT stalled_download_minutes FROM download_client_config WHERE id = 1")
        .fetch_one(pool)
        .await
}

/// Saves [`stalled_download_minutes`]; 0 to 10,080 (a week), else the
/// table's check refuses it.
pub async fn save_stalled_download_minutes(pool: &PgPool, minutes: i32) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE download_client_config SET stalled_download_minutes = $1 WHERE id = 1",
        minutes
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks `failedPending`, with `message` as the client's, every download
/// Denkeeper grabbed (in any library) that is still downloading, has
/// something left, and hasn't moved for `minutes` (queued and paused
/// ones don't count: a change of status restarts the clock). Returns the
/// clients they belong to and those clients' libraries.
pub async fn mark_stalled_downloads(
    pool: &PgPool,
    minutes: i32,
    message: &str,
) -> Result<Vec<(i32, String)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        WITH stalled AS (
            UPDATE tracked_downloads t
            SET state = 'failedPending', client_message = $2
            WHERE t.gone_at IS NULL
              AND t.state = 'downloading'
              AND t.client_status IN ('downloading', 'warning')
              AND t.remaining_size > 0
              AND t.progress_at < now() - make_interval(mins => $1)
              AND (EXISTS (SELECT 1 FROM history h
                           WHERE h.download_id = t.download_id AND h.event_type = 'grabbed')
                   OR EXISTS (SELECT 1 FROM movie_history h
                              WHERE h.download_id = t.download_id AND h.event_type = 'grabbed')
                   OR EXISTS (SELECT 1 FROM music_history h
                              WHERE h.download_id = t.download_id AND h.event_type = 'grabbed'))
            RETURNING t.download_client_id
        )
        SELECT DISTINCT s.download_client_id AS "client_id!", c.library AS "library!"
        FROM stalled s JOIN download_clients c ON c.id = s.download_client_id
        ORDER BY 1
        "#,
        minutes,
        message,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.client_id, row.library))
        .collect())
}
