//! Passwords, session tokens and the first account (D29).

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use denkeeper_db::Secret;
use denkeeper_db::sqlx::PgPool;
use sha2::{Digest, Sha256};

/// The account a fresh install gets (upstream's is `sonarr`; D85).
pub const DEFAULT_USERNAME: &str = "denkeeper";
/// Upstream's `GeneratedPasswordLength`.
const GENERATED_PASSWORD_LENGTH: usize = 20;

#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    #[error(transparent)]
    Database(#[from] denkeeper_db::sqlx::Error),
    #[error("hashing the password failed")]
    Hash,
    #[error("the system random source failed")]
    Random,
    #[error("a blocking task failed")]
    Join,
}

/// Argon2 runs at once: one per core. Each takes 19 MiB and a core for
/// a while, and anyone can ask for one by signing in, so without a
/// limit a flood of sign-ins could take every blocking thread and
/// gigabytes of memory; the rest wait their turn.
fn hashing() -> &'static tokio::sync::Semaphore {
    static HASHING: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    HASHING.get_or_init(|| {
        tokio::sync::Semaphore::new(
            std::thread::available_parallelism().map_or(2, std::num::NonZero::get),
        )
    })
}

/// An argon2id PHC string for `password`, hashed off the runtime.
///
/// # Errors
/// The hasher or the random source failing.
pub async fn hash_password(password: Secret) -> Result<String, CredentialError> {
    let _turn = hashing()
        .acquire()
        .await
        .map_err(|_| CredentialError::Join)?;
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.expose().as_bytes())
            .map(|hash| hash.to_string())
            .map_err(|_| CredentialError::Hash)
    })
    .await
    .map_err(|_| CredentialError::Join)?
}

/// Whether `password` matches `stored`; `None` checks against a throwaway
/// hash anyway, so an unknown name takes as long as a wrong password.
pub async fn verify_password(password: Secret, stored: Option<String>) -> bool {
    static DECOY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let Ok(_turn) = hashing().acquire().await else {
        return false;
    };
    tokio::task::spawn_blocking(move || {
        let known = stored.is_some();
        let stored = stored.unwrap_or_else(|| {
            DECOY
                .get_or_init(|| {
                    Argon2::default()
                        .hash_password(b"decoy")
                        .map(|hash| hash.to_string())
                        .unwrap_or_default()
                })
                .clone()
        });
        let matches = PasswordHash::new(&stored).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(password.expose().as_bytes(), &hash)
                .is_ok()
        });
        known && matches
    })
    .await
    .unwrap_or(false)
}

/// A new session token (256 random bits as hex) and the SHA-256 kept in the
/// database.
///
/// # Errors
/// The system random source failing.
pub fn new_session_token() -> Result<(String, Vec<u8>), CredentialError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| CredentialError::Random)?;
    let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let hash = token_hash(&token);
    Ok((token, hash))
}

pub fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Letters and digits, as upstream's `SecretGenerator`.
fn generate_password() -> Result<String, CredentialError> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut password = String::with_capacity(GENERATED_PASSWORD_LENGTH);
    while password.len() < GENERATED_PASSWORD_LENGTH {
        let mut byte = [0u8; 1];
        getrandom::fill(&mut byte).map_err(|_| CredentialError::Random)?;
        // 248 = 4 × 62: rejecting the rest keeps every character equally likely.
        if byte[0] < 248 {
            password.push(char::from(ALPHABET[usize::from(byte[0] % 62)]));
        }
    }
    Ok(password)
}

/// What [`ensure_initial_user`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum InitialUser {
    /// An account existed (or the method isn't forms): nothing done.
    Existing,
    /// Created with the configured password.
    Configured { username: String },
    /// Created with a generated password, to be shown once.
    Generated { username: String, password: Secret },
}

/// Upstream's `InitialUserService`: with forms sign-in and no account, create
/// one named `username` (default `sonarr`) with `password`, or a generated
/// password.
///
/// # Errors
/// Database, hashing or random source failures.
pub async fn ensure_initial_user(
    pool: &PgPool,
    username: Option<&str>,
    password: Option<&Secret>,
) -> Result<InitialUser, CredentialError> {
    if denkeeper_db::auth::user_count(pool).await? > 0
        || denkeeper_db::auth::auth_settings(pool).await?.method != "forms"
    {
        return Ok(InitialUser::Existing);
    }
    let username = username.unwrap_or(DEFAULT_USERNAME).to_owned();
    let (password, generated) = match password {
        Some(password) => (password.clone(), false),
        None => (Secret::new(generate_password()?), true),
    };
    let hash = hash_password(password.clone()).await?;
    if denkeeper_db::auth::create_user(pool, &username, &hash)
        .await?
        .is_none()
    {
        // Another instance created it first.
        return Ok(InitialUser::Existing);
    }
    Ok(if generated {
        InitialUser::Generated { username, password }
    } else {
        InitialUser::Configured { username }
    })
}

/// Gives the account a new generated password and signs out every session
/// (`--reset-password`). `None` when there is no account yet.
///
/// # Errors
/// Database, hashing or random source failures.
pub async fn reset_password(pool: &PgPool) -> Result<Option<(String, Secret)>, CredentialError> {
    let Some(user) = denkeeper_db::auth::first_user(pool).await? else {
        return Ok(None);
    };
    let password = Secret::new(generate_password()?);
    let hash = hash_password(password.clone()).await?;
    denkeeper_db::auth::update_user(pool, user.id, &user.username, &hash, None).await?;
    Ok(Some((user.username, password)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_password_verifies_against_its_hash_only() {
        let hash = hash_password(Secret::new("correct horse".to_owned()))
            .await
            .unwrap();
        assert!(
            hash.starts_with("$argon2id$"),
            "passwords are hashed with Argon2id"
        );
        assert!(
            verify_password(Secret::new("correct horse".to_owned()), Some(hash.clone())).await,
            "the right password verifies against its hash"
        );
        assert!(
            !verify_password(Secret::new("wrong".to_owned()), Some(hash)).await,
            "a wrong password fails against the hash"
        );
        assert!(
            !verify_password(Secret::new("decoy".to_owned()), None).await,
            "with no hash stored, every password fails"
        );
    }

    #[test]
    fn tokens_and_passwords_look_right() {
        let (token, hash) = new_session_token().unwrap();
        assert_eq!(token.len(), 64);
        assert_eq!(hash, token_hash(&token));
        let password = generate_password().unwrap();
        assert_eq!(password.len(), 20);
        assert!(
            password.chars().all(|c| c.is_ascii_alphanumeric()),
            "a generated password is letters and digits only"
        );
    }
}
