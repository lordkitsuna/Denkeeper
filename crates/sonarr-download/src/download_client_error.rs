//! [`DownloadClientError`]: why a call to a download client failed.

/// Upstream's `DownloadClientException` family.
#[derive(Debug, thiserror::Error)]
pub enum DownloadClientError {
    /// The client couldn't be reached (`DownloadClientUnavailableException`).
    #[error("{0}")]
    Unavailable(String),
    /// The client refused the credentials (`DownloadClientAuthenticationException`).
    #[error("{0}")]
    Authentication(String),
    /// The client answered, but not with what was asked for.
    #[error("{0}")]
    Failed(String),
    /// The stored settings don't fit the implementation.
    #[error("invalid settings: {0}")]
    Settings(String),
}
