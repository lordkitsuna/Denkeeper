//! Commands built into the server. Later steps register theirs here too.

use std::time::Duration;

use sonarr_db::commands::{self, CommandError, CommandFlags, Registry};
use sonarr_db::sqlx::PgPool;

/// How long finished commands are kept (Sonarr: one day).
const KEEP_FINISHED: Duration = Duration::from_secs(24 * 60 * 60);

/// The registry of every command this build can run.
pub fn registry(pool: PgPool) -> Registry {
    let mut registry = Registry::new();
    // Sonarr's `MessagingCleanupCommand`. Sonarr schedules it every 5 minutes;
    // the scheduler arrives in a later step, until then it runs when pushed.
    registry.register("MessagingCleanup", CommandFlags::default(), move |_| {
        let pool = pool.clone();
        async move {
            let removed = commands::trim(&pool, KEEP_FINISHED)
                .await
                .map_err(|error| CommandError::new(format!("Could not trim commands: {error}")))?;
            Ok(Some(format!("Removed {removed} finished commands")))
        }
    });
    registry
}
