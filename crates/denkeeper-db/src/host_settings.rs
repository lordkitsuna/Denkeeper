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

/// The limited API key (D199), `None` until one is made. It reads the
/// library and queues searches; the API decides what that covers.
pub async fn limited_api_key(pool: &PgPool) -> Result<Option<Secret>, sqlx::Error> {
    let stored = sqlx::query_scalar!("SELECT limited_api_key FROM host_settings WHERE id = 1")
        .fetch_optional(pool)
        .await?;
    Ok(stored.flatten().map(Secret::new))
}

/// A new limited API key in place of any old one, generated as
/// [`api_key`]'s, and returned.
pub async fn new_limited_api_key(pool: &PgPool) -> Result<Secret, sqlx::Error> {
    api_key(pool).await?;
    let generated = Uuid::new_v4().simple().to_string();
    sqlx::query!(
        "UPDATE host_settings SET limited_api_key = $1 WHERE id = 1",
        generated,
    )
    .execute(pool)
    .await?;
    Ok(Secret::new(generated))
}

/// Removes the limited API key; a client that used it is refused from then.
pub async fn remove_limited_api_key(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query!("UPDATE host_settings SET limited_api_key = NULL WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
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
