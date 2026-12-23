//! Health issues dismissed or snoozed by the user (D190).

use chrono::{DateTime, Utc};
use sqlx::PgPool;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthDismissal {
    pub id: i32,
    /// `series`, `movies` or `music`.
    pub library: String,
    /// The check's name (`IndexerStatusCheck`).
    pub source: String,
    pub message: String,
    /// Snoozed until then; `None` when dismissed for good.
    pub until: Option<DateTime<Utc>>,
}

/// The dismissals in force: snoozes that have run out are deleted first.
pub async fn health_dismissals(pool: &PgPool) -> Result<Vec<HealthDismissal>, sqlx::Error> {
    sqlx::query!("DELETE FROM health_dismissals WHERE until <= now()")
        .execute(pool)
        .await?;
    sqlx::query_as!(
        HealthDismissal,
        "SELECT id, library, source, message, until FROM health_dismissals
         ORDER BY library, source, message"
    )
    .fetch_all(pool)
    .await
}

/// Dismisses an issue (`until` `None`) or snoozes it until `until`,
/// replacing an earlier choice for the same issue.
pub async fn dismiss_health_issue(
    pool: &PgPool,
    library: &str,
    source: &str,
    message: &str,
    until: Option<DateTime<Utc>>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO health_dismissals (library, source, message, until)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (library, source, message) DO UPDATE SET until = EXCLUDED.until",
        library,
        source,
        message,
        until,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Shows a dismissed or snoozed issue again; `false` when there was none.
pub async fn restore_health_issue(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!("DELETE FROM health_dismissals WHERE id = $1", id)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}
