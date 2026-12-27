//! The delivery loop: sends due outbox deliveries and retries failures
//! with back-off, then gives up (D37).

use std::future::Future;
use std::time::Duration;

use chrono::Utc;
use denkeeper_db::connections::{self, DueDelivery};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_notifications::{Connection, Notice};

/// How often due deliveries are looked for.
const TICK: Duration = Duration::from_secs(5);
/// A claimed delivery is someone else's to retry after this long (a send
/// that hung or a crash mid-send).
const LEASE_SECONDS: f64 = 300.0;
/// Waits before each retry, by attempts made; past the end, give up.
const BACKOFF_SECONDS: [i64; 6] = [60, 300, 900, 3600, 10_800, 21_600];
/// Finished events are kept this long, for looking into problems.
const KEEP_DAYS: i64 = 7;
/// What the messages call this server (upstream's `InstanceName`).
pub const INSTANCE_NAME: &str = "Denkeeper";

/// Sends due deliveries until `stopped` resolves. Database errors are
/// logged and the next tick tries again.
pub async fn run(pool: PgPool, stopped: impl Future<Output = ()>) {
    tokio::pin!(stopped);
    let mut ticks = tokio::time::interval(TICK);
    let mut since_trim = 0_u32;
    loop {
        tokio::select! {
            () = &mut stopped => return,
            _ = ticks.tick() => {
                if let Err(error) = deliver_due(&pool).await {
                    tracing::warn!(%error, "notification delivery failed");
                }
                since_trim += 1;
                if since_trim >= 720 {
                    since_trim = 0;
                    let before = Utc::now() - chrono::Duration::days(KEEP_DAYS);
                    if let Err(error) = connections::trim_notifications(&pool, before).await {
                        tracing::warn!(%error, "trimming notifications failed");
                    }
                }
            }
        }
    }
}

/// Sends what is due now; returns how many were sent. Each connection's
/// deliveries go in their order, connections side by side: one slow or
/// unreachable (up to its timeout per send) doesn't hold the others back
/// (D181).
pub async fn deliver_due(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let due = connections::claim_due_deliveries(pool, 20, LEASE_SECONDS).await?;
    if due.is_empty() {
        return Ok(0);
    }
    // Upstream's `ConfigService.ApplicationUrl`, which Webhook payloads
    // carry; read once for the batch.
    let application_url = crate::import::script_import::application_url(pool).await?;
    let mut by_connection: Vec<(i32, Vec<DueDelivery>)> = Vec::new();
    for delivery in due {
        match by_connection
            .iter_mut()
            .find(|(id, _)| *id == delivery.connection_id)
        {
            Some((_, deliveries)) => deliveries.push(delivery),
            None => by_connection.push((delivery.connection_id, vec![delivery])),
        }
    }
    let mut tasks = tokio::task::JoinSet::new();
    for (_, deliveries) in by_connection {
        let pool = pool.clone();
        let application_url = application_url.clone();
        tasks.spawn(async move {
            let mut sent = 0;
            for delivery in deliveries {
                if deliver(&pool, &delivery, &application_url).await? {
                    sent += 1;
                }
            }
            Ok::<usize, sqlx::Error>(sent)
        });
    }
    let mut sent = 0;
    let mut failure = None;
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(Ok(count)) => sent += count,
            Ok(Err(error)) => {
                failure.get_or_insert(error);
            }
            Err(error) => tracing::warn!(%error, "a notification delivery task failed"),
        }
    }
    failure.map_or(Ok(sent), Err)
}

/// Sends one delivery and records how it went; whether it was sent.
async fn deliver(
    pool: &PgPool,
    delivery: &DueDelivery,
    application_url: &str,
) -> Result<bool, sqlx::Error> {
    match send(delivery, application_url).await {
        Ok(()) => {
            connections::delivery_sent(pool, delivery.event_id, delivery.connection_id).await?;
            Ok(true)
        }
        Err(error) => {
            let retry_at = usize::try_from(delivery.attempts - 1)
                .ok()
                .and_then(|index| BACKOFF_SECONDS.get(index))
                .map(|seconds| Utc::now() + chrono::Duration::seconds(*seconds));
            if retry_at.is_none() {
                tracing::warn!(connection = %delivery.connection_name, %error, "notification given up");
            } else {
                tracing::info!(connection = %delivery.connection_name, %error, "notification will be retried");
            }
            connections::delivery_failed(
                pool,
                delivery.event_id,
                delivery.connection_id,
                &error,
                retry_at,
            )
            .await?;
            Ok(false)
        }
    }
}

/// One delivery. An event the implementation has no message for counts as
/// sent: there is nothing to retry.
async fn send(delivery: &DueDelivery, application_url: &str) -> Result<(), String> {
    let notice: Notice = serde_json::from_value(delivery.notice.clone())
        .map_err(|error| format!("unreadable notice: {error}"))?;
    let connection = Connection::new(&delivery.implementation, &delivery.settings)
        .map_err(|error| error.to_string())?;
    connection
        .send_notice(&notice, INSTANCE_NAME, application_url)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}
