//! [`Lifecycle`]: stopping or restarting the server from a request (D59).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::watch;

/// The server's stop switch, shared with the handlers. `Default` gives
/// one wired to nothing, for tests.
#[derive(Debug, Clone)]
pub struct Lifecycle {
    stop: Arc<watch::Sender<bool>>,
    restart: Arc<AtomicBool>,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self::new(Arc::new(watch::channel(false).0))
    }
}

impl Lifecycle {
    /// Flips `stop` when asked.
    #[must_use]
    pub fn new(stop: Arc<watch::Sender<bool>>) -> Self {
        Self {
            stop,
            restart: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Stops the server; requests in flight still get their answer.
    pub fn shut_down(&self) {
        tracing::info!("shutdown requested");
        self.stop.send_replace(true);
    }

    /// Stops the server, which then starts again ([`Self::restarting`]).
    pub fn restart(&self) {
        tracing::info!("restart requested");
        self.restart.store(true, Ordering::SeqCst);
        self.stop.send_replace(true);
    }

    /// Whether a stop was asked for.
    #[must_use]
    pub fn stopping(&self) -> bool {
        *self.stop.borrow()
    }

    /// Whether the stop asked for is a restart.
    #[must_use]
    pub fn restarting(&self) -> bool {
        self.restart.load(Ordering::SeqCst)
    }
}
