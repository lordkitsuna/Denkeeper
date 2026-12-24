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
    /// The indexer answered with an error element or a feed Denkeeper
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
    /// An earlier request of the same search run failed with this, so the
    /// indexer wasn't asked again (D192); its back-off already counted
    /// the failure.
    #[error("{0}")]
    Remembered(Box<IndexerError>),
}

impl IndexerError {
    /// The same error with each of its texts passed through `change`.
    #[must_use]
    pub(crate) fn map_messages(self, change: &impl Fn(&str) -> String) -> Self {
        match self {
            Self::Unavailable(message) => Self::Unavailable(change(&message)),
            Self::Http { status, message } => Self::Http {
                status,
                message: change(&message),
            },
            Self::ApiKey(message) => Self::ApiKey(change(&message)),
            Self::RequestLimit(message) => Self::RequestLimit(change(&message)),
            Self::Feed(message) => Self::Feed(change(&message)),
            Self::Xml(message) => Self::Xml(change(&message)),
            Self::Settings(message) => Self::Settings(change(&message)),
            Self::Remembered(error) => Self::Remembered(Box::new(error.map_messages(change))),
        }
    }
}
