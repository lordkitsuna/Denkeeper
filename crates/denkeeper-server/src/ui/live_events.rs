//! Live page updates (D5, D29): PostgreSQL notifications on `sonarr_ui`
//! (and `sonarr_commands`) fanned out to browsers as Server-Sent Events.

use std::convert::Infallible;
use std::future::Future;
use std::time::Duration;

use axum::extract::State;
use axum::http::HeaderValue;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use denkeeper_db::sqlx::PgPool;
use denkeeper_db::sqlx::postgres::PgListener;
use tokio::sync::broadcast;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;

use crate::ui::ui_state::UiState;

/// Topics the database announces; anything else on the channel is ignored.
const TOPICS: &[&str] = &[
    "queue",
    "history",
    "blocklist",
    "commands",
    "imports",
    "musicfolders",
];
/// Sent when a browser fell behind and missed some: refetch everything.
const EVERYTHING: &str = "all";
/// Ends every stream: the server is shutting down, and graceful shutdown
/// waits for open responses.
const CLOSING: &str = "closing";
const RETRY_AFTER: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct LiveEvents {
    sender: broadcast::Sender<&'static str>,
}

impl Default for LiveEvents {
    fn default() -> Self {
        Self {
            sender: broadcast::channel(64).0,
        }
    }
}

impl LiveEvents {
    pub fn subscribe(&self) -> broadcast::Receiver<&'static str> {
        self.sender.subscribe()
    }

    /// Passes `payload` on when it names a topic; `false` otherwise.
    pub fn publish(&self, payload: &str) -> bool {
        let topic = match payload {
            "commands" => "commands",
            other => match TOPICS.iter().find(|topic| **topic == other) {
                Some(topic) => topic,
                None => return false,
            },
        };
        // No subscribers is fine: nobody is looking.
        let _ = self.sender.send(topic);
        true
    }

    /// Listens until `stopped` resolves, reconnecting after failures; then
    /// ends every open stream.
    pub async fn listen(&self, pool: PgPool, stopped: impl Future<Output = ()>) {
        self.listen_until(&pool, stopped).await;
        let _ = self.sender.send(CLOSING);
    }

    async fn listen_until(&self, pool: &PgPool, stopped: impl Future<Output = ()>) {
        tokio::pin!(stopped);
        loop {
            tokio::select! {
                () = &mut stopped => return,
                error = self.listen_once(pool) => {
                    tracing::warn!(%error, "live updates: listening failed; retrying");
                }
            }
            tokio::select! {
                () = &mut stopped => return,
                () = tokio::time::sleep(RETRY_AFTER) => {}
            }
        }
    }

    async fn listen_once(&self, pool: &PgPool) -> denkeeper_db::sqlx::Error {
        let mut listener = match PgListener::connect_with(pool).await {
            Ok(listener) => listener,
            Err(error) => return error,
        };
        if let Err(error) = listener.listen_all(["sonarr_ui", "sonarr_commands"]).await {
            return error;
        }
        loop {
            match listener.recv().await {
                Ok(notification) if notification.channel() == "sonarr_commands" => {
                    self.publish("commands");
                }
                Ok(notification) => {
                    self.publish(notification.payload());
                }
                Err(error) => return error,
            }
        }
    }
}

/// `GET /events`: the topics as SSE events (`event: queue`, `data: queue`),
/// with keep-alives; `X-Accel-Buffering: no` so nginx passes them at once.
pub async fn stream(State(ui): State<UiState>) -> Response {
    let events = BroadcastStream::new(ui.live.subscribe())
        .map(|received| match received {
            Ok(topic) => topic,
            Err(BroadcastStreamRecvError::Lagged(_)) => EVERYTHING,
        })
        .take_while(|topic| *topic != CLOSING)
        // Browsers drop events without data, so the topic goes there too.
        .map(|topic| Ok::<Event, Infallible>(Event::default().event(topic).data(topic)));
    let mut response = Sse::new(events)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
        .into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_topics_pass() {
        let live = LiveEvents::default();
        let mut receiver = live.subscribe();
        assert!(live.publish("queue"), "the queue is a known topic");
        assert!(
            !live.publish("<script>"),
            "markup is never published as a topic"
        );
        assert!(live.publish("commands"), "commands is a known topic");
        assert_eq!(receiver.try_recv().ok(), Some("queue"));
        assert_eq!(receiver.try_recv().ok(), Some("commands"));
        assert!(receiver.try_recv().is_err(), "nothing else");
    }
}
