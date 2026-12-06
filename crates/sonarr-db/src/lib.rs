//! PostgreSQL access for sonarr-rs: connection pool, embedded migrations and the
//! persistent command queue (docs/DECISIONS.md D3, D6).

pub mod commands;

use std::fmt;
use std::future::Future;
use std::str::FromStr;
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};

pub use sqlx;

/// Oldest PostgreSQL major version accepted (D3).
pub const MIN_SERVER_VERSION_NUM: i32 = 190_000;

/// Migrations compiled into the binary.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// A string that never shows up in `Debug` output or logs (connection URLs
/// carry passwords).
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The real value. Only for handing to the code that needs it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseOptions {
    /// `postgres://` URL. A Unix socket works too:
    /// `postgres:///sonarr?host=/run/postgresql`.
    pub url: Secret,
    pub max_connections: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum DatabaseError {
    #[error("invalid database url: {0}")]
    InvalidUrl(sqlx::Error),
    #[error("PostgreSQL {found} is not supported; sonarr-rs needs PostgreSQL 19 or newer")]
    ServerTooOld { found: String },
    #[error("migration failed: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("stopped while waiting for the database")]
    Cancelled,
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
}

/// The application's database: a connection pool on a migrated schema.
#[derive(Debug, Clone)]
pub struct Database {
    pool: PgPool,
}

impl Database {
    /// Connects, retrying with backoff until the server answers or `cancel`
    /// completes (PostgreSQL may start after us), then checks the server version
    /// and runs migrations. Version and migration errors are not retried.
    pub async fn connect(
        options: &DatabaseOptions,
        cancel: impl Future<Output = ()>,
    ) -> Result<Self, DatabaseError> {
        let connect_options = PgConnectOptions::from_str(options.url.expose())
            .map_err(DatabaseError::InvalidUrl)?
            .application_name("sonarr-rs");
        // Where we're connecting, without credentials, for the logs.
        let target = format!(
            "{}:{}/{}",
            connect_options.get_host(),
            connect_options.get_port(),
            connect_options.get_database().unwrap_or("(default)")
        );
        let pool_options = PgPoolOptions::new()
            .max_connections(options.max_connections)
            .acquire_timeout(Duration::from_secs(5));

        tokio::pin!(cancel);
        let mut delay = Duration::from_secs(1);
        let pool = loop {
            // The attempt itself can take seconds (unreachable host), so it has
            // to be cancellable too, not only the wait between attempts.
            let attempt = tokio::select! {
                _ = &mut cancel => return Err(DatabaseError::Cancelled),
                attempt = pool_options.clone().connect_with(connect_options.clone()) => attempt,
            };
            match attempt {
                Ok(pool) => break pool,
                Err(error) => {
                    tracing::warn!(%target, %error, retry_in = ?delay, "database not reachable");
                    tokio::select! {
                        _ = &mut cancel => return Err(DatabaseError::Cancelled),
                        _ = tokio::time::sleep(delay) => {}
                    }
                    delay = (delay * 2).min(Duration::from_secs(30));
                }
            }
        };

        let (version_num, version): (String, String) = sqlx::query_as(
            "SELECT current_setting('server_version_num'), current_setting('server_version')",
        )
        .fetch_one(&pool)
        .await?;
        if version_num.parse::<i32>().unwrap_or(0) < MIN_SERVER_VERSION_NUM {
            return Err(DatabaseError::ServerTooOld { found: version });
        }
        tracing::info!(%target, %version, "connected to PostgreSQL");

        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    /// Wraps an existing pool whose schema is already migrated (tests).
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// One trivial query: is the database answering?
    pub async fn check(&self) -> Result<(), sqlx::Error> {
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_is_redacted_in_debug() {
        let options = DatabaseOptions {
            url: Secret::new("postgres://user:hunter2@db/sonarr"),
            max_connections: 5,
        };
        let shown = format!("{options:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("redacted"));
    }
}
