//! The `host_settings` row: settings Sonarr keeps in `config.xml`.

use sqlx::PgPool;
use uuid::Uuid;

use crate::secret::Secret;

/// The stored API key, generated on first call (D11). Generated keys look like
/// Sonarr's: 32 lowercase hex characters from a random UUID.
pub async fn api_key(pool: &PgPool) -> Result<Secret, sqlx::Error> {
    let generated = Uuid::new_v4().simple().to_string();
    // Insert-if-absent, then read: two instances starting together agree on
    // whichever key won the insert.
    sqlx::query!(
        "INSERT INTO host_settings (id, api_key) VALUES (1, $1) ON CONFLICT (id) DO NOTHING",
        generated,
    )
    .execute(pool)
    .await?;
    let stored = sqlx::query_scalar!("SELECT api_key FROM host_settings WHERE id = 1")
        .fetch_one(pool)
        .await?;
    Ok(Secret::new(stored))
}

/// Whether dry run mode is chosen (D178). The server reads it at start:
/// a change takes effect at the next one.
pub async fn dry_run(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let stored = sqlx::query_scalar!("SELECT dry_run FROM host_settings WHERE id = 1")
        .fetch_optional(pool)
        .await?;
    Ok(stored.unwrap_or(false))
}

/// Chooses dry run mode on or off (D178), creating the settings row (and
/// its API key) when there is none yet.
pub async fn set_dry_run(pool: &PgPool, on: bool) -> Result<(), sqlx::Error> {
    api_key(pool).await?;
    sqlx::query!("UPDATE host_settings SET dry_run = $1 WHERE id = 1", on)
        .execute(pool)
        .await?;
    Ok(())
}
