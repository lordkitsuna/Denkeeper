//! [`IndexerError`]: why talking to an indexer failed.

/// Upstream's indexer exceptions, by how they are reported.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IndexerError {
    /// No connection, a timeout, or a 5xx.
    #[error("{0}")]
    Unavailable(String),
    /// A non-success status other than 5xx (401 and 403 included).
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    /// `ApiKeyException`: the indexer refused the key or wants one.
    #[error("{0}")]
    ApiKey(String),
    /// `RequestLimitReachedException`.
    #[error("{0}")]
    RequestLimit(String),
    /// The indexer answered with an error element or a feed sonarr-rs
    /// can't use (`NewznabException`, `TorznabException`,
    /// `UnsupportedFeedException`).
    #[error("{0}")]
    Feed(String),
    /// The response isn't the XML expected (`XmlException`).
    #[error("{0}")]
    Xml(String),
    /// The stored settings don't fit the implementation.
    #[error("invalid settings: {0}")]
    Settings(String),
}
