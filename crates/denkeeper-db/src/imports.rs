//! Imports from Sonarr, Radarr and Lidarr as runs (D194): each run's
//! stage and progress, and the library items it staged for the
//! background command that adds them.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgExecutor, PgPool};

use crate::commands::{self, NewCommand};

/// One import or dry run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRun {
    pub id: i32,
    /// `sonarr`, `radarr` or `lidarr`.
    pub program: String,
    pub dry_run: bool,
    pub command_id: Option<i32>,
    pub path: String,
    /// `reading`, `planning`, `settings`, `library`, `done` or `failed`.
    pub stage: String,
    pub current: Option<String>,
    pub report: Option<String>,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// A run's items by how far they are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemCounts {
    pub total: i64,
    /// Done or failed.
    pub finished: i64,
    pub failed: i64,
    /// The latest change to any of them: progress the run's own time
    /// doesn't show.
    pub last_change: Option<DateTime<Utc>>,
    /// The titles being added now.
    pub working: Vec<String>,
}

/// How far adding a staged item got. Each step is written in the
/// transaction of the write it names, so a stop or a failure in between
/// leaves the item at the step before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemStep {
    /// Nothing of it written yet.
    Staged,
    /// Its series, movie or artist row is in ([`ClaimedItem::created_id`]);
    /// its refresh, monitoring and files may not be.
    Added,
    /// All of it is in, its first refresh queued.
    Finished,
}

impl ItemStep {
    /// The step as `import_items.step` stores it; an unknown value (none
    /// passes the column's check) reads as [`Self::Staged`].
    fn from_column(step: &str) -> Self {
        match step {
            "added" => Self::Added,
            "finished" => Self::Finished,
            _ => Self::Staged,
        }
    }
}

/// A staged item claimed for adding.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimedItem {
    pub id: i64,
    pub title: String,
    pub payload: Value,
    pub step: ItemStep,
    /// The id of the series, movie or artist an earlier try made, from
    /// [`ItemStep::Added`] on.
    pub created_id: Option<i32>,
}

/// What [`stage_library`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Staged {
    /// The items the run adds: the new ones and the carried ones.
    pub total: usize,
    /// Items earlier runs of the program left half added, now the run's.
    pub carried: usize,
}

/// A finished item as the page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemOutcome {
    pub title: String,
    pub failed: bool,
    pub outcome: String,
}

/// Starts a run. An earlier run of the same command (a retry after a
/// restart) goes first, with what it staged; so do runs that finished
/// over 30 days ago, but for one holding a half-added item (failed at
/// `added`, D214), which the next run of its program carries on (the
/// audit's I4).
pub async fn start_run(
    pool: &PgPool,
    program: &str,
    dry_run: bool,
    command_id: Option<i32>,
    path: &str,
) -> Result<i32, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM import_runs r
         WHERE ($1::integer IS NOT NULL AND r.command_id = $1)
            OR (r.finished_at < now() - interval '30 days'
                AND NOT EXISTS (SELECT 1 FROM import_items i
                                WHERE i.run_id = r.id AND i.status = 'failed'
                                  AND i.step = 'added'))",
        command_id,
    )
    .execute(&mut *transaction)
    .await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO import_runs (program, dry_run, command_id, path)
         VALUES ($1, $2, $3, $4) RETURNING id",
        program,
        dry_run,
        command_id,
        path,
    )
    .fetch_one(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(id)
}

/// Moves a run to `stage` (not a finished one), with what it's on.
pub async fn set_stage(
    pool: &PgPool,
    id: i32,
    stage: &str,
    current: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE import_runs SET stage = $2, current = $3, updated_at = now()
         WHERE id = $1 AND finished_at IS NULL",
        id,
        stage,
        current,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// What a run is on now; progress, so the run isn't stalled.
pub async fn set_current(pool: &PgPool, id: i32, current: &str) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE import_runs SET current = $2, updated_at = now()
         WHERE id = $1 AND finished_at IS NULL",
        id,
        current,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The run's report before its library.
pub async fn set_report(pool: &PgPool, id: i32, report: &str) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE import_runs SET report = $2, updated_at = now() WHERE id = $1",
        id,
        report,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Ends a run, `failed` or done; a failed run's `report` says why (kept
/// when `None`).
pub async fn finish_run(
    pool: &PgPool,
    id: i32,
    failed: bool,
    report: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE import_runs
         SET stage = CASE WHEN $2 THEN 'failed' ELSE 'done' END, current = NULL,
             report = coalesce($3, report), updated_at = now(), finished_at = now()
         WHERE id = $1 AND finished_at IS NULL",
        id,
        failed,
        report,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Stages `items` (title and payload, in the old program's order) for
/// the run's library, in one transaction with the run's stage: the
/// items earlier finished runs of the same program left half added
/// (failed after their row went in) are carried into this one after
/// them, to be finished from their step; then, with any item, the run
/// moves to `library` with the report and what it's on that
/// `describe(staged)` gives, and `library_command` is queued to add
/// them; without one the run ends, done, with the report. A dry run
/// carries nothing. A run already finished is left as it is.
///
/// # Errors
/// The database's; then nothing of it is written.
pub async fn stage_library(
    pool: &PgPool,
    run_id: i32,
    items: &[(String, Value)],
    library_command: &NewCommand,
    describe: impl FnOnce(Staged) -> (String, String),
) -> Result<Staged, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let Some(run) = sqlx::query!(
        "SELECT program, dry_run FROM import_runs
         WHERE id = $1 AND finished_at IS NULL FOR UPDATE",
        run_id,
    )
    .fetch_optional(&mut *transaction)
    .await?
    else {
        return Ok(Staged::default());
    };
    let positions: Vec<i32> = (0..items.len())
        .map(|index| i32::try_from(index).unwrap_or(i32::MAX))
        .collect();
    let titles: Vec<String> = items.iter().map(|(title, _)| title.clone()).collect();
    let payloads: Vec<Value> = items.iter().map(|(_, payload)| payload.clone()).collect();
    sqlx::query!(
        "INSERT INTO import_items (run_id, position, title, payload)
         SELECT $1, position, title, payload
         FROM unnest($2::integer[], $3::text[], $4::jsonb[]) AS i (position, title, payload)",
        run_id,
        &positions,
        &titles,
        &payloads,
    )
    .execute(&mut *transaction)
    .await?;
    let carried = if run.dry_run {
        0
    } else {
        let first = i32::try_from(items.len()).unwrap_or(i32::MAX);
        sqlx::query!(
            "UPDATE import_items i
             SET run_id = $1, position = $2 + half.rank::integer, status = 'pending',
                 outcome = NULL, updated_at = now()
             FROM (SELECT item.id, row_number() OVER (ORDER BY item.run_id, item.position) AS rank
                   FROM import_items item JOIN import_runs r ON r.id = item.run_id
                   WHERE r.program = $3 AND r.id <> $1 AND r.finished_at IS NOT NULL
                     AND item.status = 'failed' AND item.step = 'added') half
             WHERE i.id = half.id",
            run_id,
            first,
            run.program,
        )
        .execute(&mut *transaction)
        .await?
        .rows_affected()
    };
    let staged = Staged {
        total: items.len() + usize::try_from(carried).unwrap_or(usize::MAX),
        carried: usize::try_from(carried).unwrap_or(usize::MAX),
    };
    let (report, current) = describe(staged);
    if staged.total == 0 {
        sqlx::query!(
            "UPDATE import_runs
             SET stage = 'done', current = NULL, report = $2, updated_at = now(),
                 finished_at = now()
             WHERE id = $1",
            run_id,
            report,
        )
        .execute(&mut *transaction)
        .await?;
    } else {
        sqlx::query!(
            "UPDATE import_runs SET stage = 'library', current = $2, report = $3, updated_at = now()
             WHERE id = $1",
            run_id,
            current,
            report,
        )
        .execute(&mut *transaction)
        .await?;
        commands::push_in(&mut transaction, library_command).await?;
    }
    transaction.commit().await?;
    Ok(staged)
}

/// Records that the item's series, movie or artist row (`created_id`) is
/// in: written in the transaction that inserts it.
pub async fn mark_added(
    executor: impl PgExecutor<'_>,
    item_id: i64,
    created_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE import_items SET step = 'added', created_id = $2, updated_at = now()
         WHERE id = $1",
        item_id,
        created_id,
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// Records that all of the item is in: written in the transaction that
/// queues its first refresh.
pub async fn mark_finished(executor: impl PgExecutor<'_>, item_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE import_items SET step = 'finished', updated_at = now()
         WHERE id = $1 AND step = 'added'",
        item_id,
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// Puts the run's items left `working` (by a job that stopped) back to
/// pending; how many.
pub async fn reset_working(pool: &PgPool, run_id: i32) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE import_items SET status = 'pending', updated_at = now()
         WHERE run_id = $1 AND status = 'working'",
        run_id,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// The run's next pending item, in order, now `working`.
pub async fn claim_item(pool: &PgPool, run_id: i32) -> Result<Option<ClaimedItem>, sqlx::Error> {
    let row = sqlx::query!(
        "UPDATE import_items SET status = 'working', updated_at = now()
         WHERE id = (SELECT id FROM import_items
                     WHERE run_id = $1 AND status = 'pending'
                     ORDER BY position LIMIT 1
                     FOR UPDATE SKIP LOCKED)
         RETURNING id, title, payload, step, created_id",
        run_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| ClaimedItem {
        id: row.id,
        title: row.title,
        payload: row.payload,
        step: ItemStep::from_column(&row.step),
        created_id: row.created_id,
    }))
}

/// Ends an item with what adding it did. Its payload is dropped, being
/// no longer needed, except for an item that failed half added
/// ([`ItemStep::Added`]): the next import of its program finishes it
/// ([`stage_library`]).
pub async fn finish_item(
    pool: &PgPool,
    id: i64,
    failed: bool,
    outcome: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE import_items
         SET status = CASE WHEN $2 THEN 'failed' ELSE 'done' END, outcome = $3,
             payload = CASE WHEN $2 AND step = 'added' THEN payload ELSE '{}'::jsonb END,
             updated_at = now()
         WHERE id = $1",
        id,
        failed,
        outcome,
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn import_run(pool: &PgPool, id: i32) -> Result<Option<ImportRun>, sqlx::Error> {
    sqlx::query_as!(
        ImportRun,
        "SELECT id, program, dry_run, command_id, path, stage, current, report,
                started_at, updated_at, finished_at
         FROM import_runs WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await
}

/// The run the import command `command_id` started, once it has.
pub async fn run_of_command(
    pool: &PgPool,
    command_id: i32,
) -> Result<Option<ImportRun>, sqlx::Error> {
    sqlx::query_as!(
        ImportRun,
        "SELECT id, program, dry_run, command_id, path, stage, current, report,
                started_at, updated_at, finished_at
         FROM import_runs WHERE command_id = $1
         ORDER BY id DESC LIMIT 1",
        command_id,
    )
    .fetch_optional(pool)
    .await
}

/// The latest runs, newest first.
pub async fn recent_runs(pool: &PgPool, limit: i64) -> Result<Vec<ImportRun>, sqlx::Error> {
    sqlx::query_as!(
        ImportRun,
        "SELECT id, program, dry_run, command_id, path, stage, current, report,
                started_at, updated_at, finished_at
         FROM import_runs ORDER BY id DESC LIMIT $1",
        limit,
    )
    .fetch_all(pool)
    .await
}

pub async fn item_counts(pool: &PgPool, run_id: i32) -> Result<ItemCounts, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT count(*) AS "total!",
                  count(*) FILTER (WHERE status IN ('done', 'failed')) AS "finished!",
                  count(*) FILTER (WHERE status = 'failed') AS "failed!",
                  max(updated_at) AS last_change,
                  coalesce(array_agg(title ORDER BY position) FILTER (WHERE status = 'working'),
                           '{}') AS "working!"
           FROM import_items WHERE run_id = $1"#,
        run_id,
    )
    .fetch_one(pool)
    .await?;
    Ok(ItemCounts {
        total: row.total,
        finished: row.finished,
        failed: row.failed,
        last_change: row.last_change,
        working: row.working,
    })
}

/// The run's finished items, in order; only the failed ones with
/// `failed_only`.
pub async fn item_outcomes(
    pool: &PgPool,
    run_id: i32,
    failed_only: bool,
) -> Result<Vec<ItemOutcome>, sqlx::Error> {
    sqlx::query_as!(
        ItemOutcome,
        r#"SELECT title, status = 'failed' AS "failed!", coalesce(outcome, '') AS "outcome!"
           FROM import_items
           WHERE run_id = $1 AND status IN ('done', 'failed')
             AND (NOT $2 OR status = 'failed')
           ORDER BY position"#,
        run_id,
        failed_only,
    )
    .fetch_all(pool)
    .await
}

/// Runs whose library is still being added, oldest first: the ones a
/// start resumes.
pub async fn unfinished_library_runs(pool: &PgPool) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM import_runs WHERE stage = 'library' AND finished_at IS NULL ORDER BY id"
    )
    .fetch_all(pool)
    .await
}

/// Whether an import from `program` is still adding its library.
pub async fn library_running(pool: &PgPool, program: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM import_runs
                          WHERE program = $1 AND stage = 'library' AND finished_at IS NULL)
           AS "running!""#,
        program,
    )
    .fetch_one(pool)
    .await
}

/// Whether `ImportLibrary` (the background command) is queued or running
/// for the run.
pub async fn library_queued(pool: &PgPool, run_id: i32) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM commands
                          WHERE name = 'ImportLibrary'
                            AND body = jsonb_build_object('runId', $1::integer)
                            AND status IN ('queued', 'started'))
           AS "queued!""#,
        run_id,
    )
    .fetch_one(pool)
    .await
}
