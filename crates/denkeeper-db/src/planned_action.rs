//! What dry run mode (D178) kept instead of doing: `planned_actions`.

use chrono::DateTime;
use chrono::Utc;
use denkeeper_profiles::Library;
use sqlx::PgPool;

/// An action dry run mode didn't take. Text, as the page shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewPlannedAction<'a> {
    /// `None` for what belongs to no library (a backup).
    pub library: Option<Library>,
    /// What would have been done: `import`, `rename`, `grab`, ...
    pub action: &'a str,
    /// The series, movie, artist or release it is for.
    pub subject: &'a str,
    /// The file, folder or release it starts from; may be empty.
    pub source: &'a str,
    /// Where it would have ended; may be empty.
    pub target: &'a str,
}

/// A stored planned action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedAction {
    pub id: i64,
    /// `series`, `movies` or `music`; `None` for no library.
    pub library: Option<String>,
    pub action: String,
    pub subject: String,
    pub source: String,
    pub target: String,
    pub first_planned_at: DateTime<Utc>,
    pub last_planned_at: DateTime<Utc>,
    /// How often it was planned: each RSS sync or poll finds it again.
    pub times: i32,
}

fn library_name(library: Library) -> &'static str {
    match library {
        Library::Series => "series",
        Library::Movies => "movies",
        Library::Music => "music",
    }
}

/// Keeps `action`; one planned before counts again instead of adding a
/// row.
pub async fn record_planned_action(
    pool: &PgPool,
    action: &NewPlannedAction<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO planned_actions (library, action, subject, source, target)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (plan_key) DO UPDATE
         SET last_planned_at = now(), times = planned_actions.times + 1",
        action.library.map(library_name),
        action.action,
        action.subject,
        action.source,
        action.target,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A page of planned actions, the most recently planned first.
pub async fn planned_actions(
    pool: &PgPool,
    limit: i64,
    offset: i64,
) -> Result<Vec<PlannedAction>, sqlx::Error> {
    sqlx::query_as!(
        PlannedAction,
        "SELECT id, library, action, subject, source, target, first_planned_at,
                last_planned_at, times
         FROM planned_actions
         ORDER BY last_planned_at DESC, id DESC
         LIMIT $1 OFFSET $2",
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

/// How many planned actions are kept.
pub async fn planned_action_count(pool: &PgPool) -> Result<i64, sqlx::Error> {
    let count = sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM planned_actions"#)
        .fetch_one(pool)
        .await?;
    Ok(count)
}

/// Forgets every planned action; returns how many there were.
pub async fn clear_planned_actions(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!("DELETE FROM planned_actions")
        .execute(pool)
        .await?;
    Ok(done.rows_affected())
}
