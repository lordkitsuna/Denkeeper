//! [`Database`]: connecting, the version gate and migrations.

use std::future::Future;
use std::time::Duration;

use sqlx::migrate::Migrator;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};

use crate::secret::Secret;

/// Oldest PostgreSQL server accepted, as `server_version_num` (D3: 19).
pub const MIN_SERVER_VERSION_NUM: i32 = 190_000;

/// Migrations compiled into the binary.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseOptions {
    /// `postgres://` URL. A Unix socket works too:
    /// `postgres:///sonarr?host=/run/postgresql`. Empty by default; must be set.
    pub url: Secret,
    pub max_connections: u32,
}

impl Default for DatabaseOptions {
    fn default() -> Self {
        Self {
            url: Secret::default(),
            max_connections: 10,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DatabaseError {
    #[error("invalid database url: {0}")]
    InvalidUrl(sqlx::Error),
    #[error("PostgreSQL {found} is not supported; Denkeeper needs PostgreSQL 19 or newer")]
    ServerTooOld { found: String },
    #[error("migration failed: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// `cancel` completed before the database answered.
    #[error("stopped while waiting for the database")]
    Cancelled,
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
}

#[derive(sqlx::FromRow)]
struct ServerVersion {
    number: String,
    text: String,
}

/// The application's database: a connection pool on a migrated schema.
#[derive(Debug, Clone)]
pub struct Database {
    pool: PgPool,
}

/// Settings every connection starts with.
///
/// `plan_cache_mode`: sqlx prepares every statement, and after five runs
/// PostgreSQL may switch to a generic plan, which can't use an index for
/// the optional filters most reads take (`$1 IS NULL OR id = ANY($1)`):
/// the queue's episode read scanned 198,000 episodes for 150 (D34,
/// docs/db-performance.md). A custom plan per run sees the actual values;
/// planning costs well under a millisecond for these queries.
pub const SESSION_SETTINGS: [(&str, &str); 1] = [("plan_cache_mode", "force_custom_plan")];

impl Database {
    /// Connects, retrying with backoff until the server answers or `cancel`
    /// completes (PostgreSQL may start after us), then checks the server version
    /// and runs migrations. Version and migration errors are not retried.
    pub async fn connect(
        options: &DatabaseOptions,
        cancel: impl Future<Output = ()>,
    ) -> Result<Self, DatabaseError> {
        Self::connect_then(options, cancel, |_| async {}).await
    }

    /// [`Self::connect`], running `before_migrations` once the server
    /// answers and before the migrations: restoring a backup's dump (D61)
    /// needs the server up and the schema not yet touched. It gets the
    /// pool, to read what it needs of the schema as it stands.
    pub async fn connect_then<Step: Future<Output = ()>>(
        options: &DatabaseOptions,
        cancel: impl Future<Output = ()>,
        before_migrations: impl FnOnce(PgPool) -> Step,
    ) -> Result<Self, DatabaseError> {
        use std::str::FromStr;

        let connect_options = PgConnectOptions::from_str(options.url.expose())
            .map_err(DatabaseError::InvalidUrl)?
            .application_name("denkeeper")
            .options(SESSION_SETTINGS);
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

        let version = sqlx::query_as::<_, ServerVersion>(
            "SELECT current_setting('server_version_num') AS number, \
                    current_setting('server_version') AS text",
        )
        .fetch_one(&pool)
        .await?;
        if version.number.parse::<i32>().unwrap_or(0) < MIN_SERVER_VERSION_NUM {
            return Err(DatabaseError::ServerTooOld {
                found: version.text,
            });
        }
        tracing::info!(%target, version = %version.text, "connected to PostgreSQL");

        before_migrations(pool.clone()).await;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    /// Wraps an existing pool whose schema is already migrated (tests).
    #[must_use]
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    #[must_use]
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

/// The server's version (`server_version`), for `/api/v5/system/status`.
pub async fn server_version(pool: &sqlx::PgPool) -> Result<String, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT current_setting('server_version') AS "version!""#)
        .fetch_one(pool)
        .await
}

/// How many migrations have run (API v5's `migrationVersion` is a 32-bit
/// number; the migrations' own versions are dates).
pub async fn migration_count(pool: &sqlx::PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM _sqlx_migrations WHERE success"#)
        .fetch_one(pool)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_debug_hides_the_url() {
        let options = DatabaseOptions {
            url: Secret::new("postgres://user:hunter2@db/sonarr".to_owned()),
            ..DatabaseOptions::default()
        };
        let shown = format!("{options:?}");
        assert!(!shown.contains("hunter2"), "secret leaked into {shown}");
    }
}
