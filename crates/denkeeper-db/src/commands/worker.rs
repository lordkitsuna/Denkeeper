//! [`Worker`]: runs queued commands, keeps their leases alive, records results.

use std::any::Any;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

use crate::commands::command::{Command, Outcome, Priority};
use crate::commands::queue;
use crate::commands::registry::Registry;

#[derive(Debug, Clone)]
pub struct WorkerOptions {
    /// Commands run at once (Sonarr's executor uses 3 threads).
    pub concurrency: usize,
    /// Slots beyond `concurrency` only high-priority commands take (the
    /// download poll): three long commands, a large cleanup, a library
    /// import and a rescan, don't stop imports for hours (D261).
    pub reserved_for_high: usize,
    /// How long a claim lasts without a heartbeat.
    pub lease: Duration,
    /// Check the queue at least this often even without a notification.
    pub poll_interval: Duration,
    /// On shutdown, how long running commands get to finish before they are
    /// stopped and put back in the queue.
    pub shutdown_grace: Duration,
}

impl Default for WorkerOptions {
    fn default() -> Self {
        Self {
            concurrency: 3,
            reserved_for_high: 1,
            lease: Duration::from_secs(60),
            poll_interval: Duration::from_secs(5),
            shutdown_grace: Duration::from_secs(10),
        }
    }
}

/// Runs commands from the queue until shut down.
#[derive(Debug)]
pub struct Worker {
    pool: PgPool,
    registry: Arc<Registry>,
    options: WorkerOptions,
    owner: Uuid,
}

impl Worker {
    /// A worker with a fresh lease owner id.
    #[must_use]
    pub fn new(pool: PgPool, registry: Arc<Registry>, options: WorkerOptions) -> Self {
        Self {
            pool,
            registry,
            options,
            owner: Uuid::new_v4(),
        }
    }

    /// This worker's lease owner id.
    #[must_use]
    pub fn owner(&self) -> Uuid {
        self.owner
    }

    /// Runs until `shutdown` completes; then waits up to the grace period for
    /// running commands, stops the rest and returns them to the queue.
    pub async fn run(self, shutdown: impl Future<Output = ()>) -> Result<(), sqlx::Error> {
        let mut listener = PgListener::connect_with(&self.pool).await?;
        listener.listen(queue::NOTIFY_CHANNEL).await?;

        let mut running: JoinSet<()> = JoinSet::new();
        let mut poll = tokio::time::interval(self.options.poll_interval);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);

        tracing::info!(owner = %self.owner, concurrency = self.options.concurrency, "command worker started");
        loop {
            if let Err(error) = queue::recover_expired(&self.pool).await {
                tracing::warn!(%error, "could not recover expired commands");
            }
            while running.len() < self.options.concurrency + self.options.reserved_for_high {
                let floor = if running.len() < self.options.concurrency {
                    Priority::Low
                } else {
                    Priority::High
                };
                match queue::claim_from(&self.pool, self.owner, self.options.lease, floor).await {
                    Ok(Some(command)) => {
                        running.spawn(run_one(
                            self.pool.clone(),
                            self.registry.clone(),
                            self.owner,
                            self.options.lease,
                            command,
                        ));
                    }
                    Ok(None) => break,
                    Err(error) => {
                        tracing::warn!(%error, "could not claim a command");
                        break;
                    }
                }
            }

            tokio::select! {
                _ = &mut shutdown => break,
                notification = listener.recv() => {
                    if let Err(error) = notification {
                        // PgListener reconnects on the next recv; don't spin meanwhile.
                        tracing::warn!(%error, "command notifications interrupted");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
                _ = poll.tick() => {}
                Some(_) = running.join_next(), if !running.is_empty() => {}
            }
        }

        tracing::info!(running = running.len(), "command worker stopping");
        let grace = tokio::time::sleep(self.options.shutdown_grace);
        tokio::pin!(grace);
        while !running.is_empty() {
            tokio::select! {
                _ = running.join_next() => {}
                _ = &mut grace => {
                    running.abort_all();
                    while running.join_next().await.is_some() {}
                }
            }
        }
        let released = queue::release_owned(&self.pool, self.owner).await?;
        if released > 0 {
            tracing::info!(released, "returned interrupted commands to the queue");
        }
        Ok(())
    }
}

/// Aborts the task when dropped, so stopping a run also stops its handler.
struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Held by a running disk-access command (moves, renames, manual
/// imports, retags) and by work elsewhere that must not run beside one:
/// the download poll's imports and the rescans, which don't need the
/// queue's disk-access slot for themselves (upstream gives it to its
/// `ProcessMonitoredDownloads`, which the poll does here). One process,
/// so an in-memory lock suffices.
pub static DISK_ACCESS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn run_one(
    pool: PgPool,
    registry: Arc<Registry>,
    owner: Uuid,
    lease: Duration,
    command: Command,
) {
    let id = command.id;
    let attempt = command.attempts;
    let name = command.name.clone();
    let Some(definition) = registry.get(&command.name) else {
        // Sonarr can't queue an unknown name; one can still arrive from an
        // older or newer version of this program sharing the database.
        let outcome = Outcome::Failed {
            message: format!("Unknown command: {name}"),
            exception: None,
        };
        record(&pool, id, owner, attempt, &outcome).await;
        return;
    };

    tracing::info!(id, %name, attempt = command.attempts, "command started");
    let disk_access = command.requires_disk_access;
    let started = definition.start(command);
    // In its own task so a panic is caught as a JoinError, not lost.
    let mut handler = AbortOnDrop(tokio::spawn(async move {
        // The queue already runs one disk-access command at a time; the
        // lock also keeps out work that isn't a command of its own (D181).
        let _disk = if disk_access {
            Some(DISK_ACCESS.lock().await)
        } else {
            None
        };
        started.await
    }));
    let mut beat = tokio::time::interval(lease / 3);
    beat.tick().await;
    let mut extended = tokio::time::Instant::now();

    let outcome = loop {
        tokio::select! {
            joined = &mut handler.0 => break match joined {
                Ok(Ok(message)) => Outcome::Completed { message },
                Ok(Err(error)) => Outcome::Failed { message: error.message, exception: error.detail },
                Err(error) if error.is_panic() => Outcome::Failed {
                    message: "Command failed unexpectedly".to_owned(),
                    exception: Some(panic_text(error.into_panic())),
                },
                Err(_) => return, // aborted: shutdown handles it
            },
            _ = beat.tick() => match queue::heartbeat(&pool, id, owner, attempt, lease).await {
                Ok(true) => extended = tokio::time::Instant::now(),
                Ok(false) => {
                    // Recovered by someone else; running on would run it twice.
                    tracing::warn!(id, %name, "lost the command's lease; stopping it");
                    return;
                }
                // The lease has run out unextended: another run may have
                // it by now.
                Err(error) if extended.elapsed() >= lease => {
                    tracing::warn!(id, %name, %error, "heartbeats failed for the whole lease; stopping it");
                    return;
                }
                Err(error) => tracing::warn!(id, %name, %error, "heartbeat failed"),
            },
        }
    };
    record(&pool, id, owner, attempt, &outcome).await;
}

async fn record(pool: &PgPool, id: i32, owner: Uuid, attempt: i32, outcome: &Outcome) {
    match queue::finish(pool, id, owner, attempt, outcome).await {
        Ok(true) => match outcome {
            Outcome::Completed { .. } => tracing::info!(id, "command completed"),
            Outcome::Failed { message, .. } => tracing::warn!(id, %message, "command failed"),
        },
        Ok(false) => tracing::warn!(
            id,
            "command was taken over before it finished; result dropped"
        ),
        Err(error) => tracing::error!(id, %error, "could not record the command's result"),
    }
}

fn panic_text(payload: Box<dyn Any + Send>) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        return (*text).to_owned();
    }
    if let Some(text) = payload.downcast_ref::<String>() {
        return text.clone();
    }
    "panic".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_payloads_become_text() {
        assert_eq!(panic_text(Box::new("boom")), "boom");
        assert_eq!(panic_text(Box::new(String::from("bang"))), "bang");
        assert_eq!(panic_text(Box::new(42)), "panic");
    }
}
