//! Runs queued commands: claims them, keeps their leases alive, records results.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

use super::{Command, CommandFlags, NewCommand, Outcome, Priority, Trigger};

/// A handler's failure: `message` is shown to the user, `detail` goes to the
/// command's `exception` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError {
    pub message: String,
    pub detail: Option<String>,
}

impl CommandError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            detail: None,
        }
    }
}

/// `Ok(message)`: completed, with an optional completion message.
pub type HandlerResult = Result<Option<String>, CommandError>;
type HandlerFuture = Pin<Box<dyn Future<Output = HandlerResult> + Send>>;
type Handler = Arc<dyn Fn(Command) -> HandlerFuture + Send + Sync>;

/// A command the worker knows how to run.
#[derive(Clone)]
pub struct Definition {
    /// Canonical name, as Sonarr spells it (`RefreshSeries`).
    pub name: String,
    pub flags: CommandFlags,
    /// Runs allowed before a command whose worker keeps dying is `orphaned`.
    pub max_attempts: i32,
    handler: Handler,
}

impl std::fmt::Debug for Definition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Definition")
            .field("name", &self.name)
            .field("flags", &self.flags)
            .field("max_attempts", &self.max_attempts)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("unknown command: {0}")]
pub struct UnknownCommand(pub String);

/// The commands this instance can run, looked up case-insensitively like
/// Sonarr's `GetCommand`.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    by_key: HashMap<String, Definition>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `handler` for `name`. A later registration of the same name
    /// replaces the earlier one.
    pub fn register<F, Fut>(&mut self, name: &str, flags: CommandFlags, handler: F) -> &mut Self
    where
        F: Fn(Command) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        let handler: Handler = Arc::new(move |command| Box::pin(handler(command)));
        self.by_key.insert(
            name.to_ascii_lowercase(),
            Definition {
                name: name.to_owned(),
                flags,
                max_attempts: 2,
                handler,
            },
        );
        self
    }

    pub fn get(&self, name: &str) -> Option<&Definition> {
        self.by_key.get(&name.to_ascii_lowercase())
    }

    /// A [`NewCommand`] with the canonical name and flags of `name`'s definition.
    pub fn new_command(
        &self,
        name: &str,
        body: Value,
        priority: Priority,
        trigger: Trigger,
    ) -> Result<NewCommand, UnknownCommand> {
        let definition = self
            .get(name)
            .ok_or_else(|| UnknownCommand(name.to_owned()))?;
        Ok(NewCommand {
            name: definition.name.clone(),
            body,
            priority,
            trigger,
            flags: definition.flags,
            send_updates_to_client: false,
            update_scheduled_task: true,
            client_user_agent: None,
            max_attempts: definition.max_attempts,
        })
    }
}

#[derive(Debug, Clone)]
pub struct WorkerOptions {
    /// Commands run at once (Sonarr's executor uses 3 threads).
    pub concurrency: usize,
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
    pub fn new(pool: PgPool, registry: Arc<Registry>, options: WorkerOptions) -> Self {
        Self {
            pool,
            registry,
            options,
            owner: Uuid::new_v4(),
        }
    }

    /// This worker's lease owner id.
    pub fn owner(&self) -> Uuid {
        self.owner
    }

    /// Runs until `shutdown` completes; then waits up to the grace period for
    /// running commands, stops the rest and returns them to the queue.
    pub async fn run(self, shutdown: impl Future<Output = ()>) -> Result<(), sqlx::Error> {
        let mut listener = PgListener::connect_with(&self.pool).await?;
        listener.listen(super::NOTIFY_CHANNEL).await?;

        let mut running: JoinSet<()> = JoinSet::new();
        let mut poll = tokio::time::interval(self.options.poll_interval);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);

        tracing::info!(owner = %self.owner, concurrency = self.options.concurrency, "command worker started");
        loop {
            if let Err(error) = super::recover_expired(&self.pool).await {
                tracing::warn!(%error, "could not recover expired commands");
            }
            while running.len() < self.options.concurrency {
                match super::claim(&self.pool, self.owner, self.options.lease).await {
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
        let released = super::release_owned(&self.pool, self.owner).await?;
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

async fn run_one(
    pool: PgPool,
    registry: Arc<Registry>,
    owner: Uuid,
    lease: Duration,
    command: Command,
) {
    let id = command.id;
    let name = command.name.clone();
    let Some(definition) = registry.get(&command.name) else {
        // Sonarr can't queue an unknown name; one can still arrive from an
        // older or newer version of this program sharing the database.
        let outcome = Outcome::Failed {
            message: format!("Unknown command: {name}"),
            exception: None,
        };
        record(&pool, id, owner, &outcome).await;
        return;
    };

    tracing::info!(id, %name, attempt = command.attempts, "command started");
    // In its own task so a panic is caught as a JoinError, not lost.
    let mut handler = AbortOnDrop(tokio::spawn((definition.handler)(command)));
    let mut beat = tokio::time::interval(lease / 3);
    beat.tick().await;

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
            _ = beat.tick() => match super::heartbeat(&pool, id, owner, lease).await {
                Ok(true) => {}
                Ok(false) => {
                    // Recovered by someone else; running on would run it twice.
                    tracing::warn!(id, %name, "lost the command's lease; stopping it");
                    return;
                }
                Err(error) => tracing::warn!(id, %name, %error, "heartbeat failed"),
            },
        }
    };
    record(&pool, id, owner, &outcome).await;
}

async fn record(pool: &PgPool, id: i32, owner: Uuid, outcome: &Outcome) {
    match super::finish(pool, id, owner, outcome).await {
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

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_matches_names_case_insensitively_and_keeps_canonical_name() {
        let mut registry = Registry::new();
        let flags = CommandFlags {
            requires_disk_access: true,
            ..CommandFlags::default()
        };
        registry.register("RefreshSeries", flags, |_| async { Ok(None) });
        let new = registry
            .new_command(
                "refreshseries",
                serde_json::json!({}),
                Priority::Normal,
                Trigger::Manual,
            )
            .unwrap();
        assert_eq!(new.name, "RefreshSeries");
        assert!(new.flags.requires_disk_access);
        assert!(
            registry
                .new_command(
                    "Nope",
                    serde_json::json!({}),
                    Priority::Normal,
                    Trigger::Manual
                )
                .is_err()
        );
    }

    #[test]
    fn panic_payloads_become_text() {
        assert_eq!(panic_text(Box::new("boom")), "boom");
        assert_eq!(panic_text(Box::new(String::from("bang"))), "bang");
        assert_eq!(panic_text(Box::new(42)), "panic");
    }
}
