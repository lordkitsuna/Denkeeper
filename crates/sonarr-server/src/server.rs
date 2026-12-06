//! Binds the configured listeners and serves one router on all of them.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::app;
use crate::client_info::Peer;
use crate::config::ServerConfig;
use crate::listen::{self, ListenError, UnixBinding};
use crate::ping::HealthCheck;

/// Listeners bound and ready; nothing is accepted until [`Server::serve`].
#[derive(Debug)]
pub struct Server {
    router: Router,
    unix: Option<UnixBinding>,
    tcp: Option<TcpListener>,
}

impl Server {
    /// Binds every configured listener. Fails without serving anything if one
    /// can't be bound, so a half-started instance never runs. `health` is what
    /// `/ping` checks.
    pub async fn bind(
        config: &ServerConfig,
        health: Arc<dyn HealthCheck>,
    ) -> Result<Self, ListenError> {
        let unix = match &config.socket_path {
            Some(path) => Some(listen::bind_unix(path, config.socket_mode)?),
            None => None,
        };
        let tcp = match config.tcp_bind {
            Some(addr) => Some(listen::bind_tcp(addr).await?),
            None => None,
        };
        Ok(Self {
            router: app::router(config, health),
            unix,
            tcp,
        })
    }

    /// The TCP address actually bound (useful with port 0).
    #[must_use]
    pub fn tcp_address(&self) -> Option<SocketAddr> {
        self.tcp.as_ref().and_then(|tcp| tcp.local_addr().ok())
    }

    /// Serves until `shutdown` completes, then lets in-flight requests finish.
    /// The socket file is removed on return.
    pub async fn serve(
        self,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> std::io::Result<()> {
        let (stop_tx, stop_rx) = watch::channel(false);
        let mut tasks = JoinSet::new();

        // Held until every server has stopped, then dropped to remove the file.
        let mut socket_file = None;

        if let Some(UnixBinding { listener, file }) = self.unix {
            tracing::info!(path = %file.path().display(), "listening on unix socket");
            socket_file = Some(file);
            let service = self
                .router
                .clone()
                .into_make_service_with_connect_info::<Peer>();
            let stop = stopped(stop_rx.clone());
            tasks.spawn(async move {
                axum::serve(listener, service)
                    .with_graceful_shutdown(stop)
                    .await
            });
        }

        if let Some(listener) = self.tcp {
            if let Ok(addr) = listener.local_addr() {
                tracing::info!(%addr, "listening on tcp (HTTP/1.1)");
            }
            let service = self.router.into_make_service_with_connect_info::<Peer>();
            let stop = stopped(stop_rx.clone());
            tasks.spawn(async move {
                axum::serve(listener, service)
                    .with_graceful_shutdown(stop)
                    .await
            });
        }

        tokio::spawn(async move {
            shutdown.await;
            tracing::info!("shutting down");
            let _ = stop_tx.send(true);
        });

        let mut result = Ok(());
        while let Some(joined) = tasks.join_next().await {
            let outcome = joined.unwrap_or_else(|error| Err(std::io::Error::other(error)));
            if let Err(error) = outcome {
                tracing::error!(%error, "listener failed");
                if result.is_ok() {
                    result = Err(error);
                }
                // One listener failing stops the others: no half-running instance.
                tasks.abort_all();
            }
        }

        drop(socket_file);
        result
    }
}

async fn stopped(mut stop: watch::Receiver<bool>) {
    // An error means the sender is gone, which also means stop.
    let _ = stop.wait_for(|stop| *stop).await;
}
