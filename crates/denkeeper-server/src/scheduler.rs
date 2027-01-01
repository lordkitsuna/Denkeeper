//! The scheduler: pushes commands on an interval (upstream's `Scheduler`
//! and `TaskManager`). Run times live in `scheduled_tasks`, so a restart
//! doesn't reset them.

use std::future::Future;
use std::time::Duration;

use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Priority, Registry, Trigger};
use denkeeper_db::sqlx::PgPool;
use serde_json::json;

/// How often due tasks are looked for (upstream's timer: 30 seconds).
const TICK: Duration = Duration::from_secs(30);

/// Upstream's default tasks that exist here: name, interval in minutes and
/// the priority the command is pushed with.
const TASKS: &[(&str, i32, Priority)] = &[
    // Radarr's `CheckForFinishedDownloadInterval` (default 1) sets it;
    // a set interval is kept (D170).
    (
        command_names::REFRESH_MONITORED_DOWNLOADS,
        1,
        Priority::High,
    ),
    (command_names::MESSAGING_CLEANUP, 5, Priority::Low),
    (command_names::RSS_SYNC, 15, Priority::Low),
    // Delayed and held releases judged again when due, not only at an
    // RSS sync, whose interval may be a day (D192).
    (command_names::PROCESS_PENDING_RELEASES, 15, Priority::Low),
    // Seasons missing episodes moved onto their pack (D257); each season
    // is searched at most once a day.
    (command_names::FILL_SEASON_PACKS, 60, Priority::Low),
    // D33: hourly is plenty; it only acts once a day passes the retention.
    (command_names::ARCHIVE_LOG_FILES, 60, Priority::Low),
    // D34: daily; moves history past `history.archive_after_days`.
    (command_names::ARCHIVE_HISTORY, 1440, Priority::Low),
    // Upstream: daily (D54).
    (command_names::CLEAN_UP_RECYCLE_BIN, 1440, Priority::Low),
    // Upstream checks on events and every six hours; with checks this
    // cheap, every five minutes catches changes for notifications (D37).
    (command_names::CHECK_HEALTH, 5, Priority::Low),
    // Sonarr's every 12 hours and Radarr's daily; each fetches only what
    // upstream's should-refresh rules pick (D156).
    (command_names::REFRESH_SERIES, 720, Priority::Low),
    (command_names::REFRESH_MOVIE, 1440, Priority::Low),
    // Lidarr's daily `RefreshArtistCommand`, by `ShouldRefreshArtist`
    // (D177).
    (command_names::REFRESH_ARTIST, 1440, Priority::Low),
    // Lidarr's daily `RescanFoldersCommand`: changed files in every music
    // root folder (D177).
    (command_names::RESCAN_FOLDERS, 1440, Priority::Low),
    // Radarr's daily `RefreshCollectionsCommand` (D157).
    (command_names::REFRESH_COLLECTIONS, 1440, Priority::Low),
    // Upstream's `ImportListSyncCommand` every 5 minutes; each list is
    // only fetched once its own minimum refresh interval passed (D47).
    (command_names::IMPORT_LIST_SYNC, 5, Priority::Low),
    // The general settings' interval in days (D60); this is upstream's
    // default, 7 days.
    (command_names::BACKUP, 10_080, Priority::Low),
];

/// Registers the tasks, then pushes each when due until `stopped` resolves.
/// A database error is logged and the next tick tries again.
pub async fn run(pool: PgPool, registry: &Registry, stopped: impl Future<Output = ()>) {
    for (name, interval, _) in TASKS {
        let registered = if *name == command_names::RSS_SYNC {
            // The indexer settings' interval (D53), 0 for off.
            match denkeeper_db::client_settings::indexer_settings(&pool).await {
                Ok(settings) => apply_rss_interval(&pool, settings.rss_sync_interval).await,
                Err(error) => Err(error),
            }
        } else if *name == command_names::BACKUP {
            match crate::backup::settings(&pool).await {
                Ok(settings) => apply_backup_interval(&pool, settings.backup_interval).await,
                Err(error) => Err(error),
            }
        } else if *name == command_names::REFRESH_MONITORED_DOWNLOADS {
            commands::register_scheduled_task(&pool, name, *interval).await
        } else {
            commands::ensure_scheduled_task(&pool, name, *interval).await
        };
        if let Err(error) = registered {
            tracing::warn!(task = name, %error, "could not register scheduled task");
        }
    }
    tokio::pin!(stopped);
    let mut ticks = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            () = &mut stopped => return,
            _ = ticks.tick() => push_due(&pool, registry).await,
        }
    }
}

/// Schedules `RssSync` every `minutes`, or not at all for 0 (upstream's
/// "0 to disable"); its run times are kept.
///
/// # Errors
/// The database's.
pub async fn apply_rss_interval(
    pool: &PgPool,
    minutes: i32,
) -> Result<(), denkeeper_db::sqlx::Error> {
    if minutes > 0 {
        commands::ensure_scheduled_task(pool, command_names::RSS_SYNC, minutes).await
    } else {
        commands::remove_scheduled_task(pool, command_names::RSS_SYNC).await
    }
}

/// Schedules `Backup` every `days`, kept to 1 to 7 as upstream's
/// `GetBackupInterval`; its run times are kept.
///
/// # Errors
/// The database's.
pub async fn apply_backup_interval(
    pool: &PgPool,
    days: i32,
) -> Result<(), denkeeper_db::sqlx::Error> {
    commands::ensure_scheduled_task(pool, command_names::BACKUP, days.clamp(1, 7) * 1440).await
}

async fn push_due(pool: &PgPool, registry: &Registry) {
    let due = match commands::claim_due_tasks(pool).await {
        Ok(due) => due,
        Err(error) => {
            tracing::warn!(%error, "could not read scheduled tasks");
            return;
        }
    };
    for name in due {
        let priority = TASKS
            .iter()
            .find(|(task, _, _)| *task == name)
            .map_or(Priority::Low, |(_, _, priority)| *priority);
        let command = match registry.new_command(&name, json!({}), priority, Trigger::Scheduled) {
            Ok(command) => command,
            Err(error) => {
                tracing::warn!(task = %name, %error, "scheduled task has no command");
                continue;
            }
        };
        if let Err(error) = commands::push(pool, &command).await {
            tracing::warn!(task = %name, %error, "could not queue scheduled task");
        }
    }
}
