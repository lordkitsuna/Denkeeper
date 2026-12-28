//! `ImportLibrary` (D194, 22c): adds the series, movies, collections and
//! artists an import staged, a few at a time, each from TMDB or
//! MusicBrainz under the clients' shared pace. The import itself finished
//! when it staged them; this goes on in the background. Items are claimed
//! one by one from the run, so a restart picks up from those still
//! pending; an item left half added goes on from the step it reached
//! (`import_items.step`), on the row it made.

use std::sync::Arc;

use denkeeper_db::commands::{self, Command, CommandError, HandlerResult, Registry};
use denkeeper_db::imports::{self, ClaimedItem, ItemCounts, ItemStep};
use denkeeper_db::sqlx::{PgConnection, PgPool};
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::tmdb::TmdbClient;
use serde_json::{Value, json};
use tokio::task::JoinSet;

use crate::import_job::import_progress::ImportProgress;
use crate::upstream_import::import_log::ImportLog;

/// The command's name; its body is `{"runId": <run>}`.
pub const COMMAND: &str = "ImportLibrary";

/// Items added at once. The clients pace their requests across all of
/// them, so this only keeps the next request ready while one waits for
/// its answer.
const AT_ONCE: usize = 4;

/// The metadata clients the items are added from.
#[derive(Debug, Clone, Default)]
pub struct LibraryClients {
    pub tmdb: Option<Arc<TmdbClient>>,
    pub musicbrainz: Option<Arc<MusicBrainzClient>>,
}

/// What adding one item did: its report lines, and how many of them are
/// failures (an item fails when any is).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemResult {
    pub lines: Vec<String>,
    pub failures: usize,
}

impl ItemResult {
    #[must_use]
    pub fn done(line: impl Into<String>) -> Self {
        let mut log = ImportLog::default();
        log.done(line);
        Self::from_log(log)
    }

    #[must_use]
    pub fn failed(line: impl Into<String>) -> Self {
        let mut log = ImportLog::default();
        log.failed(line);
        Self::from_log(log)
    }

    #[must_use]
    pub fn from_log(log: ImportLog) -> Self {
        Self {
            lines: log.lines,
            failures: log.failures,
        }
    }

    /// Adds these lines and failures to an import's log.
    pub fn into_log(self, log: &mut ImportLog) {
        log.lines.extend(self.lines);
        log.failures += self.failures;
    }
}

/// Where adding one item is: its row of `import_items` (none for the
/// command line's inline import), the step an earlier try reached and
/// the row that try made. The add writes each step in the transaction of
/// the write it names, and goes on from the step it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemPlace {
    item_id: Option<i64>,
    pub step: ItemStep,
    created_id: Option<i32>,
}

impl ItemPlace {
    /// An item added there and then, with no row to record steps in.
    pub const INLINE: Self = Self {
        item_id: None,
        step: ItemStep::Staged,
        created_id: None,
    };

    #[must_use]
    pub fn of(item: &ClaimedItem) -> Self {
        Self {
            item_id: Some(item.id),
            step: item.step,
            created_id: item.created_id,
        }
    }

    /// The series, movie or artist an earlier try made, when it got that
    /// far: the add goes on with it instead of looking it up.
    #[must_use]
    pub fn resumed(&self) -> Option<i32> {
        match self.step {
            ItemStep::Staged => None,
            ItemStep::Added | ItemStep::Finished => self.created_id,
        }
    }

    /// Records the row the item made, in the transaction that inserts it.
    ///
    /// # Errors
    /// The database's.
    pub async fn mark_added(
        &self,
        connection: &mut PgConnection,
        created_id: i32,
    ) -> Result<(), denkeeper_db::sqlx::Error> {
        match self.item_id {
            Some(item_id) => imports::mark_added(connection, item_id, created_id).await,
            None => Ok(()),
        }
    }

    /// Records that all of the item is in, in the transaction that queues
    /// its first refresh.
    ///
    /// # Errors
    /// The database's.
    pub async fn mark_finished(
        &self,
        connection: &mut PgConnection,
    ) -> Result<(), denkeeper_db::sqlx::Error> {
        match self.item_id {
            Some(item_id) => imports::mark_finished(connection, item_id).await,
            None => Ok(()),
        }
    }
}

/// The body that queues the run's library.
#[must_use]
pub fn command_body(run_id: i32) -> Value {
    json!({ "runId": run_id })
}

/// `ImportLibrary` for the run, to queue.
#[must_use]
pub fn queued(run_id: i32) -> commands::NewCommand {
    crate::command_queue::queued(COMMAND, command_body(run_id))
}

/// Registers `ImportLibrary`: long running, so exclusive commands wait.
pub fn register(registry: &mut Registry, pool: PgPool, clients: LibraryClients) {
    let flags = commands::CommandFlags {
        is_long_running: true,
        ..commands::CommandFlags::default()
    };
    registry.register(COMMAND, flags, move |command| {
        let pool = pool.clone();
        let clients = clients.clone();
        async move { handle(&pool, &clients, &command).await }
    });
}

async fn handle(pool: &PgPool, clients: &LibraryClients, command: &Command) -> HandlerResult {
    let run_id = command.body["runId"]
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .ok_or_else(|| CommandError::new("ImportLibrary needs a runId".to_owned()))?;
    let summary = run_library(pool, clients, run_id).await.map_err(|error| {
        CommandError::new(format!("Adding the imported library failed: {error}"))
    })?;
    Ok(Some(summary))
}

/// Queues `ImportLibrary` for every run whose library isn't finished:
/// at start, for runs a stop interrupted. A run already queued or running
/// isn't queued twice.
///
/// # Errors
/// The database's.
pub async fn resume(pool: &PgPool) -> Result<usize, denkeeper_db::sqlx::Error> {
    let runs = imports::unfinished_library_runs(pool).await?;
    for run_id in &runs {
        commands::push(pool, &queued(*run_id)).await?;
    }
    Ok(runs.len())
}

/// Refuses an import from `program` while an earlier one is still adding
/// its library: both would plan the same items.
///
/// # Errors
/// A [`CommandError`] saying so, or the database's.
pub async fn refuse_while_adding(pool: &PgPool, program: &str) -> Result<(), CommandError> {
    let running = imports::library_running(pool, program)
        .await
        .map_err(|error| CommandError::new(error.to_string()))?;
    if running {
        return Err(CommandError::new(
            "An earlier import from here is still adding its library; wait for it to finish (Settings > Import shows how far it is)"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Ends an import's own part, in one transaction: `items` (title and
/// payload) are staged in the run, the items earlier imports of its
/// program left half added are carried in to be finished, and with any
/// item the run moves to its library, `report` kept, and its library is
/// queued for the background; with none the run is done. So a stop can't
/// leave a run at a stage with half its items. The report as the run
/// keeps it, with a line for the carried items.
///
/// # Errors
/// The database's; then nothing of it is written.
pub async fn after_import(
    pool: &PgPool,
    progress: &ImportProgress,
    report: &str,
    items: &[(String, Value)],
) -> Result<String, denkeeper_db::sqlx::Error> {
    let Some(run_id) = progress.run_id() else {
        return Ok(report.to_owned());
    };
    let mut kept = report.to_owned();
    imports::stage_library(pool, run_id, items, &queued(run_id), |staged| {
        if staged.carried > 0 {
            kept.push_str(&format!(
                "\n{} item(s) an earlier import left half added are finished in the background too.",
                staged.carried
            ));
        }
        (
            kept.clone(),
            format!("Adding {} in the background", staged.total),
        )
    })
    .await?;
    Ok(kept)
}

/// Adds the run's pending items, [`AT_ONCE`] at a time, then ends the
/// run. A summary for the command's message.
///
/// # Errors
/// The database's; the run stays unfinished, for the next start.
pub async fn run_library(
    pool: &PgPool,
    clients: &LibraryClients,
    run_id: i32,
) -> Result<String, String> {
    let database = |error: denkeeper_db::sqlx::Error| error.to_string();
    let Some(run) = imports::import_run(pool, run_id).await.map_err(database)? else {
        return Ok(format!("Import run {run_id} is gone; nothing to add"));
    };
    if run.finished_at.is_some() {
        return Ok(format!("Import run {run_id} has finished already"));
    }
    imports::reset_working(pool, run_id)
        .await
        .map_err(database)?;
    let mut workers = JoinSet::new();
    for _ in 0..AT_ONCE {
        let pool = pool.clone();
        let clients = clients.clone();
        let program = run.program.clone();
        workers.spawn(async move { work(&pool, &clients, &program, run_id).await });
    }
    let mut failure = None;
    while let Some(joined) = workers.join_next().await {
        let error = match joined {
            Ok(Ok(())) => continue,
            Ok(Err(error)) => error.to_string(),
            Err(error) => format!("a worker stopped: {error}"),
        };
        failure.get_or_insert(error);
    }
    if let Some(error) = failure {
        return Err(error);
    }
    let counts = imports::item_counts(pool, run_id).await.map_err(database)?;
    imports::finish_run(pool, run_id, false, None)
        .await
        .map_err(database)?;
    tracing::info!(
        run = run_id,
        added = counts.finished - counts.failed,
        failed = counts.failed,
        "import's library added"
    );
    Ok(summary(&run.program, counts))
}

/// One worker: claims and adds items until none are pending.
async fn work(
    pool: &PgPool,
    clients: &LibraryClients,
    program: &str,
    run_id: i32,
) -> Result<(), denkeeper_db::sqlx::Error> {
    while let Some(item) = imports::claim_item(pool, run_id).await? {
        let result = add_item(pool, clients, program, &item).await;
        let outcome = result.lines.join("\n");
        imports::finish_item(pool, item.id, result.failures > 0, &outcome).await?;
    }
    Ok(())
}

/// Adds one staged item as its program's import does.
pub async fn add_item(
    pool: &PgPool,
    clients: &LibraryClients,
    program: &str,
    item: &ClaimedItem,
) -> ItemResult {
    match program {
        "sonarr" => match &clients.tmdb {
            Some(tmdb) => crate::sonarr_import::apply_library::add_staged(pool, tmdb, item).await,
            None => ItemResult::failed(format!(
                "{}: adding needs a TMDB key ([metadata] tmdb_api_key)",
                item.title
            )),
        },
        "radarr" => match &clients.tmdb {
            Some(tmdb) => crate::radarr_import::radarr_library::add_staged(pool, tmdb, item).await,
            None => ItemResult::failed(format!(
                "{}: adding needs a TMDB key ([metadata] tmdb_api_key)",
                item.title
            )),
        },
        "lidarr" => match &clients.musicbrainz {
            Some(client) => {
                crate::lidarr_import::lidarr_library::add_staged(pool, client, item).await
            }
            None => ItemResult::failed(format!(
                "artist {}: adding needs MusicBrainz, whose client couldn't be set up",
                item.title
            )),
        },
        other => ItemResult::failed(format!("{}: no import from {other}", item.title)),
    }
}

/// The command's message once the run's library is added.
fn summary(program: &str, counts: ItemCounts) -> String {
    let what = match program {
        "sonarr" => "series",
        "radarr" => "movies and collections",
        _ => "artists",
    };
    match counts.failed {
        0 => format!("Added the import's {} {what}", counts.finished),
        failed => format!(
            "Added {} of the import's {} {what}; {failed} failed (Settings > Import lists them)",
            counts.finished - failed,
            counts.finished
        ),
    }
}
