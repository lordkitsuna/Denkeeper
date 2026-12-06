//! [`Registry`]: the commands this instance can run, and their handlers.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;

use crate::commands::command::{Command, CommandFlags, NewCommand, Priority, Trigger};

/// A handler's failure: `message` is shown to the user, `detail` goes to the
/// command's `exception` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError {
    /// What went wrong, for the user.
    pub message: String,
    /// Detail for the command's `exception` field.
    pub detail: Option<String>,
}

impl CommandError {
    /// A failure with a message and no detail.
    #[must_use]
    pub fn new(message: String) -> Self {
        Self {
            message,
            detail: None,
        }
    }
}

/// `Ok(message)`: completed, with an optional completion message.
pub type HandlerResult = Result<Option<String>, CommandError>;
pub(crate) type HandlerFuture = Pin<Box<dyn Future<Output = HandlerResult> + Send>>;
type Handler = Arc<dyn Fn(Command) -> HandlerFuture + Send + Sync>;

/// A command the worker knows how to run.
#[derive(Clone)]
pub struct Definition {
    /// Canonical name, as Sonarr spells it (`RefreshSeries`).
    pub name: String,
    /// How it may run next to other commands.
    pub flags: CommandFlags,
    /// Runs allowed before a command whose worker keeps dying is `orphaned`.
    pub max_attempts: i32,
    handler: Handler,
}

impl Definition {
    /// Starts the handler on `command`.
    pub(crate) fn start(&self, command: Command) -> HandlerFuture {
        (self.handler)(command)
    }
}

impl fmt::Debug for Definition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Definition")
            .field("name", &self.name)
            .field("flags", &self.flags)
            .field("max_attempts", &self.max_attempts)
            .finish_non_exhaustive()
    }
}

/// No definition has this name.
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
    /// An empty registry.
    #[must_use]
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

    /// The definition registered as `name`, in any letter case.
    #[must_use]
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
        assert_eq!(new.name, "RefreshSeries", "the canonical name is stored");
        assert!(
            new.flags.requires_disk_access,
            "flags come from the definition"
        );
        assert!(
            registry
                .new_command(
                    "Nope",
                    serde_json::json!({}),
                    Priority::Normal,
                    Trigger::Manual
                )
                .is_err(),
            "unregistered names are rejected"
        );
    }
}
