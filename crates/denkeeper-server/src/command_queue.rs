//! Commands queued by the server's own work, as upstream's event handlers
//! push them.

use denkeeper_db::commands::{CommandFlags, NewCommand, Priority, Trigger};
use serde_json::Value;

/// A command queued after a handler's own work, as upstream's event
/// handlers push one.
pub(crate) fn queued(name: &str, body: Value) -> NewCommand {
    NewCommand {
        name: name.to_owned(),
        body,
        priority: Priority::Normal,
        trigger: Trigger::Unspecified,
        flags: CommandFlags {
            is_long_running: true,
            ..CommandFlags::default()
        },
        send_updates_to_client: false,
        update_scheduled_task: true,
        client_user_agent: None,
        max_attempts: 2,
        suppress_messages: false,
    }
}
