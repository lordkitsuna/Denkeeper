//! Web UI accounts, sessions and sign-in settings (D29).

use chrono::{DateTime, TimeDelta, Utc};
use sqlx::PgPool;

/// How the UI is protected: upstream's `AuthenticationMethod` and
/// `AuthenticationRequired`, as their v5 names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSettings {
    /// `forms` or `external`.
    pub method: String,
    /// `enabled` or `disabledForLocalAddresses`.
    pub required: String,
}

/// The settings; the defaults (`forms`, `enabled`) before the settings row
/// exists.
pub async fn auth_settings(pool: &PgPool) -> Result<AuthSettings, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT authentication_method, authentication_required FROM host_settings WHERE id = 1"
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map_or_else(
        || AuthSettings {
            method: "forms".to_owned(),
            required: "enabled".to_owned(),
        },
        |row| AuthSettings {
            method: row.authentication_method,
            required: row.authentication_required,
        },
    ))
}

/// Stores the settings. Values outside the allowed ones fail on the table's
/// checks. Needs the settings row, which the API key creates at start.
pub async fn set_auth_settings(pool: &PgPool, settings: &AuthSettings) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE host_settings SET authentication_method = $1, authentication_required = $2
         WHERE id = 1",
        settings.method,
        settings.required,
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: i32,
    pub username: String,
    /// argon2id PHC string.
    pub password_hash: String,
}

pub async fn user_count(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM users"#)
        .fetch_one(pool)
        .await
}

/// Adds an account; `None` when one with that name (any case) exists.
pub async fn create_user(
    pool: &PgPool,
    username: &str,
    password_hash: &str,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO users (username, password_hash) VALUES ($1, $2)
         ON CONFLICT (lower(username)) DO NOTHING RETURNING id",
        username,
        password_hash,
    )
    .fetch_optional(pool)
    .await
}

/// The account named `username`, case ignored as upstream's lookup.
pub async fn find_user(pool: &PgPool, username: &str) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as!(
        User,
        "SELECT id, username, password_hash FROM users WHERE lower(username) = lower($1)",
        username,
    )
    .fetch_optional(pool)
    .await
}

/// The oldest account (upstream keeps one).
pub async fn first_user(pool: &PgPool) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as!(
        User,
        "SELECT id, username, password_hash FROM users ORDER BY id LIMIT 1"
    )
    .fetch_optional(pool)
    .await
}

/// Changes an account's name and password and signs out its other
/// sessions (all but `keep`).
pub async fn update_user(
    pool: &PgPool,
    id: i32,
    username: &str,
    password_hash: &str,
    keep: Option<&[u8]>,
) -> Result<(), sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query!(
        "UPDATE users SET username = $2, password_hash = $3 WHERE id = $1",
        id,
        username,
        password_hash,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!(
        "DELETE FROM sessions WHERE user_id = $1 AND token_hash IS DISTINCT FROM $2",
        id,
        keep,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

/// A signed-in browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub user_id: i32,
    pub username: String,
    /// Whether the cookie outlives the browser ("remember me").
    pub persistent: bool,
}

pub async fn create_session(
    pool: &PgPool,
    token_hash: &[u8],
    user_id: i32,
    persistent: bool,
    expires_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO sessions (token_hash, user_id, persistent, expires_at)
         VALUES ($1, $2, $3, $4)",
        token_hash,
        user_id,
        persistent,
        expires_at,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The signed-in account for a session not expired at `now`, moving its
/// expiry to `extend_to` (sliding, as upstream's cookie) once it has fallen
/// an hour behind, so most requests only read. Expired sessions are left
/// for [`delete_expired_sessions`].
pub async fn session(
    pool: &PgPool,
    token_hash: &[u8],
    now: DateTime<Utc>,
    extend_to: DateTime<Utc>,
) -> Result<Option<Session>, sqlx::Error> {
    let Some(row) = sqlx::query!(
        "SELECT s.user_id, u.username, s.persistent, s.expires_at
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = $1 AND s.expires_at > $2",
        token_hash,
        now,
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    if row.expires_at < extend_to - TimeDelta::hours(1) {
        sqlx::query!(
            "UPDATE sessions SET expires_at = greatest(expires_at, $2) WHERE token_hash = $1",
            token_hash,
            extend_to,
        )
        .execute(pool)
        .await?;
    }
    Ok(Some(Session {
        user_id: row.user_id,
        username: row.username,
        persistent: row.persistent,
    }))
}

/// Deletes sessions expired at `now` (run by `MessagingCleanup`); how
/// many went.
pub async fn delete_expired_sessions(
    pool: &PgPool,
    now: DateTime<Utc>,
) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM sessions WHERE expires_at <= $1", now)
        .execute(pool)
        .await?;
    Ok(deleted.rows_affected())
}

pub async fn delete_session(pool: &PgPool, token_hash: &[u8]) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM sessions WHERE token_hash = $1", token_hash)
        .execute(pool)
        .await?;
    Ok(())
}
