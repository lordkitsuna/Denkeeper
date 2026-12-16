//! [`ImportListError`]: why a list couldn't be read.

#[derive(Debug, thiserror::Error)]
pub enum ImportListError {
    #[error("{0}")]
    Settings(String),
    #[error("{0}")]
    Http(#[from] reqwest::Error),
    /// The list answered with a status it shouldn't (upstream's
    /// `HttpException`).
    #[error("HTTP {status}")]
    Status { status: u16, redirect: bool },
    #[error("{0}")]
    Parse(String),
    /// The feed isn't one the list reads (upstream's
    /// `UnsupportedFeedException`).
    #[error("{0}")]
    Unsupported(String),
}
