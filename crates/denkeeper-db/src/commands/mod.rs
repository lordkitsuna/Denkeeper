//! The persistent command queue (docs/DECISIONS.md D6).
//!
//! Sonarr keeps its queue in memory and marks every started command
//! `orphaned` after a restart (FINDINGS.md). Here the table is the queue:
//! claiming, leases, retries and exclusivity are all transactions on it, so a
//! crash or restart loses nothing.

mod command;
mod command_activity;
pub mod command_names;
mod queue;
mod registry;
mod scheduled_task;
mod worker;

pub use command::{
    Command, CommandFlags, CommandResult, NewCommand, Outcome, Priority, Pushed, Status, Trigger,
};
pub use command_activity::{CommandActivity, RunningCommand, command_activity};
pub use queue::{
    CancelError, NOTIFY_CHANNEL, Recovered, cancel, cancel_queued, claim, claim_from, finish, get,
    heartbeat, list_recent, paused, progress, push, push_in, recover_expired, release_owned,
    set_paused, trim,
};
pub use registry::{CommandError, Definition, HandlerResult, Registry, UnknownCommand};
pub use scheduled_task::{
    ScheduledTask, claim_due_tasks, ensure_scheduled_task, register_scheduled_task,
    remove_scheduled_task, scheduled_tasks,
};
pub use worker::{DISK_ACCESS, Worker, WorkerOptions};
