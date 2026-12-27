//! The database log (D124): upstream's `DatabaseTarget`. A `tracing`
//! layer hands info-and-above events to a channel; a task writes them in
//! batches, as upstream's `SlowRunningAsyncTargetWrapper` does every half
//! second, and keeps seven days (upstream's `TrimLogDatabase`).

use std::fmt::Write as _;
use std::time::Duration;

use chrono::Utc;
use denkeeper_db::log_events::{self, NewLogEvent};
use denkeeper_db::sqlx::PgPool;
use tokio::sync::mpsc;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

/// Events waiting to be written; past this, new ones are dropped rather
/// than holding memory (a database that is down for long).
const QUEUE: usize = 4096;
/// Upstream's `TimeToSleepBetweenBatches`.
const BATCH_PAUSE: Duration = Duration::from_millis(500);
/// Upstream trims events older than seven days, daily.
const KEEP_DAYS: i64 = 7;
const TRIM_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// The layer; see [`channel`].
pub struct DatabaseLog {
    sender: mpsc::Sender<NewLogEvent>,
}

/// The layer and the receiving end [`write_events`] drains.
#[must_use]
pub fn channel() -> (DatabaseLog, mpsc::Receiver<NewLogEvent>) {
    let (sender, receiver) = mpsc::channel(QUEUE);
    (DatabaseLog { sender }, receiver)
}

/// Upstream's level names, lower case.
fn level_name(level: Level) -> &'static str {
    match level {
        Level::ERROR => "error",
        Level::WARN => "warn",
        Level::INFO => "info",
        Level::DEBUG => "debug",
        Level::TRACE => "trace",
    }
}

/// An event's message, then its other fields as `name=value`.
#[derive(Default)]
struct Message {
    text: String,
    fields: String,
}

impl Visit for Message {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.text.push_str(value);
        } else {
            let _ = write!(self.fields, " {}={value}", field.name());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.text, "{value:?}");
        } else {
            let _ = write!(self.fields, " {}={value:?}", field.name());
        }
    }
}

/// Whether an event goes to the database: info and above, and not the
/// database driver's own (writing them would log again).
fn wanted(level: Level, target: &str) -> bool {
    level <= Level::INFO && !target.starts_with("sqlx")
}

impl<S: Subscriber> Layer<S> for DatabaseLog {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        let metadata = event.metadata();
        if !wanted(*metadata.level(), metadata.target()) {
            return;
        }
        let mut message = Message::default();
        event.record(&mut message);
        let text = format!("{}{}", message.text, message.fields);
        // Full or closed: the event is dropped; the file log still has it.
        let _ = self.sender.try_send(NewLogEvent {
            time: Utc::now(),
            level: level_name(*metadata.level()),
            logger: metadata
                .target()
                .strip_prefix("denkeeper_")
                .unwrap_or(metadata.target())
                .to_owned(),
            message: text.trim().to_owned(),
        });
    }
}

/// Writes queued events until `receiver` closes, trimming old ones at the
/// start and daily. A failed write is reported to stderr, not logged
/// (that would queue another event).
pub async fn write_events(pool: PgPool, mut receiver: mpsc::Receiver<NewLogEvent>) {
    let mut trim = tokio::time::interval(TRIM_EVERY);
    let mut batch = Vec::new();
    loop {
        tokio::select! {
            _ = trim.tick() => {
                let before = Utc::now() - chrono::Duration::days(KEEP_DAYS);
                if let Err(error) = log_events::trim_log_events(&pool, before).await {
                    eprintln!("Denkeeper: trimming the database log failed: {error}");
                }
            }
            received = receiver.recv_many(&mut batch, 256) => {
                if received == 0 {
                    return;
                }
                if let Err(error) = log_events::insert_log_events(&pool, &batch).await {
                    eprintln!("Denkeeper: {} log event(s) not stored: {error}", batch.len());
                }
                batch.clear();
                tokio::time::sleep(BATCH_PAUSE).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn info_and_above_are_kept_with_their_fields() {
        let (layer, mut receiver) = channel();
        let subscriber = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!("not kept");
            tracing::info!(target: "sqlx::query", "not kept either");
            tracing::warn!(series_id = 4, "series refresh failed");
            tracing::info!(target: "denkeeper_server::scheduler", "started");
        });
        let warn = receiver.try_recv().unwrap();
        assert_eq!(warn.level, "warn");
        assert_eq!(warn.message, "series refresh failed series_id=4");
        let info = receiver.try_recv().unwrap();
        assert_eq!(
            (info.level, info.logger.as_str()),
            ("info", "server::scheduler")
        );
        assert!(
            receiver.try_recv().is_err(),
            "events below info are not kept"
        );
    }
}
