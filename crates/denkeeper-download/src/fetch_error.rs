//! [`FetchError`]: why a release's torrent or NZB couldn't be fetched from
//! its indexer.

/// Why fetching a release's torrent or NZB failed. The text never holds
/// the URL, which carries the indexer's key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    /// The indexer answered 404 or 410: it no longer has the release
    /// (upstream's `ReleaseUnavailableException`, raised by
    /// `TorrentClientBase` and `UsenetClientBase`).
    #[error("{0}")]
    Gone(String),
    /// Anything else (no connection, a timeout, another HTTP status such
    /// as 429 or a 5xx, a bad redirect, a file too large): the release may
    /// still be there (upstream's `ReleaseDownloadException`).
    #[error("{0}")]
    Failed(String),
}

impl FetchError {
    /// The error for a download of a `what` ("torrent", "nzb") answered
    /// with the HTTP status `status`, as upstream words it.
    pub(crate) fn from_status(what: &str, status: u16) -> Self {
        let message = format!("Downloading {what} failed: HTTP {status}");
        if matches!(status, 404 | 410) {
            Self::Gone(message)
        } else {
            Self::Failed(message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_not_found_and_gone_mean_the_release_is_gone() {
        for status in [404, 410] {
            assert_eq!(
                FetchError::from_status("torrent", status),
                FetchError::Gone(format!("Downloading torrent failed: HTTP {status}")),
                "upstream's ReleaseUnavailableException"
            );
        }
        for status in [400, 401, 403, 429, 500, 502, 503, 504] {
            assert!(
                matches!(
                    FetchError::from_status("nzb", status),
                    FetchError::Failed(_)
                ),
                "HTTP {status} may pass: the release isn't gone"
            );
        }
    }
}
