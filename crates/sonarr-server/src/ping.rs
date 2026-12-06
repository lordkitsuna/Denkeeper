//! `GET`/`HEAD /ping`, Sonarr's unauthenticated health probe.
//!
//! Upstream (`Sonarr.Http/Ping/PingController.cs`) reads the config table
//! through a 5-second cache and answers `{"status":"OK"}`, or 500 with
//! `{"status":"Error"}` when the read throws. Only success is cached there, so
//! a failing database is re-checked on every ping; same here.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Serialize;

/// How long a successful check is reused (upstream: 5 s).
const CACHE_FOR: Duration = Duration::from_secs(5);
/// A check slower than this counts as a failure; a hung database must not hang
/// the health probe.
const CHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// `PingResource` in the v5 OpenAPI spec.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PingResource {
    /// `OK` or `Error`.
    pub status: Option<String>,
}

/// Something `/ping` can ask "are you working?".
pub trait HealthCheck: Send + Sync + 'static {
    /// `true` when healthy.
    fn check(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;
}

impl HealthCheck for sonarr_db::Database {
    fn check(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async move {
            match sonarr_db::Database::check(self).await {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(%error, "ping: database check failed");
                    false
                }
            }
        })
    }
}

/// A fixed answer, for tests and tools that run without a database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedHealth {
    /// Always passes.
    Healthy,
    /// Always fails.
    Unhealthy,
}

impl HealthCheck for FixedHealth {
    fn check(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        let healthy = *self == FixedHealth::Healthy;
        Box::pin(async move { healthy })
    }
}

/// `/ping`'s state: the check and when it last passed.
pub struct PingState {
    health: Arc<dyn HealthCheck>,
    last_ok: Mutex<Option<Instant>>,
}

impl PingState {
    /// Checks `health`, nothing cached yet.
    #[must_use]
    pub fn new(health: Arc<dyn HealthCheck>) -> Self {
        Self {
            health,
            last_ok: Mutex::new(None),
        }
    }

    async fn healthy(&self) -> bool {
        let fresh = self
            .last_ok
            .lock()
            .map(|last| last.is_some_and(|at| at.elapsed() < CACHE_FOR))
            .unwrap_or(false);
        if fresh {
            return true;
        }
        let ok = match tokio::time::timeout(CHECK_TIMEOUT, self.health.check()).await {
            Ok(ok) => ok,
            Err(_) => {
                tracing::warn!(timeout = ?CHECK_TIMEOUT, "ping: health check timed out");
                false
            }
        };
        if let Ok(mut last) = self.last_ok.lock() {
            *last = ok.then(Instant::now);
        }
        ok
    }
}

/// The `/ping` handler.
pub async fn ping(State(state): State<Arc<PingState>>) -> (StatusCode, Json<PingResource>) {
    if state.healthy().await {
        (
            StatusCode::OK,
            Json(PingResource {
                status: Some("OK".to_owned()),
            }),
        )
    } else {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(PingResource {
                status: Some("Error".to_owned()),
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// Counts checks; answers whatever `healthy` says.
    struct Probe {
        healthy: AtomicBool,
        calls: AtomicUsize,
    }

    impl HealthCheck for Probe {
        fn check(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let healthy = self.healthy.load(Ordering::SeqCst);
            Box::pin(async move { healthy })
        }
    }

    #[tokio::test]
    async fn success_is_cached_failure_is_not() {
        let probe = Arc::new(Probe {
            healthy: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
        });
        let state = Arc::new(PingState::new(probe.clone()));

        let (status, Json(body)) = ping(State(state.clone())).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body.status.as_deref(), Some("Error"));
        let _ = ping(State(state.clone())).await;
        assert_eq!(
            probe.calls.load(Ordering::SeqCst),
            2,
            "failures are re-checked"
        );

        probe.healthy.store(true, Ordering::SeqCst);
        let (status, Json(body)) = ping(State(state.clone())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.status.as_deref(), Some("OK"));
        let _ = ping(State(state.clone())).await;
        assert_eq!(probe.calls.load(Ordering::SeqCst), 3, "success is cached");
    }

    struct Hangs;

    impl HealthCheck for Hangs {
        fn check(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_hanging_check_is_a_failure() {
        let state = Arc::new(PingState::new(Arc::new(Hangs)));
        let (status, _) = ping(State(state)).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    }
}
