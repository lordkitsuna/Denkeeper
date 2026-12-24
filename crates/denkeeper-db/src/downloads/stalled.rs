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
/// of the enabled clients in `client_ids` (those the poll just read,
/// D192) that Denkeeper grabbed in that client's library, is still
/// downloading, has something left, isn't held by the client (stopped
/// or checking), and hasn't moved for `minutes` (queued and paused ones
/// don't count: a change of status restarts the clock). Returns the
/// clients they belong to and those clients' libraries.
///
/// Only the client's own library's history counts: its failed download
/// handling fails only downloads grabbed there, so one grabbed in
/// another library would stay `failedPending` for good.
pub async fn mark_stalled_downloads(
    pool: &PgPool,
    minutes: i32,
    message: &str,
    client_ids: &[i32],
) -> Result<Vec<(i32, String)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        WITH stalled AS (
            UPDATE tracked_downloads t
            SET state = 'failedPending', client_message = $2
            FROM download_clients c
            WHERE c.id = t.download_client_id
              AND c.enable
              AND t.download_client_id = ANY($3)
              AND t.gone_at IS NULL
              AND t.state = 'downloading'
              AND t.client_status IN ('downloading', 'warning')
              AND NOT t.client_on_hold
              AND t.remaining_size > 0
              AND t.progress_at < now() - make_interval(mins => $1)
              AND CASE c.library
                      WHEN 'movies' THEN EXISTS (
                          SELECT 1 FROM movie_history h
                          WHERE h.download_id = t.download_id AND h.event_type = 'grabbed')
                      WHEN 'music' THEN EXISTS (
                          SELECT 1 FROM music_history h
                          WHERE h.download_id = t.download_id AND h.event_type = 'grabbed')
                      ELSE EXISTS (
                          SELECT 1 FROM history h
                          WHERE h.download_id = t.download_id AND h.event_type = 'grabbed')
                  END
            RETURNING t.download_client_id, c.library
        )
        SELECT DISTINCT download_client_id AS "client_id!", library AS "library!"
        FROM stalled
        ORDER BY 1
        "#,
        minutes,
        message,
        client_ids,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.client_id, row.library))
        .collect())
}

/// Restarts the stall clock of every download `client_id` still holds
/// (D192), for the first good poll since the client was last watched
/// (after a poll error, a restart, a paused queue or the client being
/// disabled): that time isn't counted as standing still. Returns how
/// many downloads it touched.
pub async fn restart_stall_clocks(pool: &PgPool, client_id: i32) -> Result<u64, sqlx::Error> {
    let restarted = sqlx::query!(
        "UPDATE tracked_downloads SET progress_at = now()
         WHERE download_client_id = $1 AND gone_at IS NULL",
        client_id
    )
    .execute(pool)
    .await?;
    Ok(restarted.rows_affected())
}
