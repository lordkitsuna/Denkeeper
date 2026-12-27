//! [`FetchError`]: why a release's torrent or NZB couldn't be fetched from
//! its indexer.

use std::time::Duration;

/// Why fetching a release's torrent or NZB failed. The text never holds
/// the URL, which carries the indexer's key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    /// The indexer answered 404 or 410: it no longer has the release
    /// (upstream's `ReleaseUnavailableException`, raised by
    /// `TorrentClientBase` and `UsenetClientBase`).
    #[error("{0}")]
    Gone(String),
    /// The indexer answered 429 (upstream's `TooManyRequestsException`
    /// inside its `ReleaseDownloadException`): the release may still be
    /// there. `retry_after` is the wait its `Retry-After` asked for, when
    /// given in seconds; upstream also reads an HTTP date, here none.
    #[error("{message}")]
    TooManyRequests {
        message: String,
        retry_after: Option<Duration>,
    },
    /// Anything else (no connection, a timeout, another HTTP status such
    /// as a 5xx, a bad redirect, a file too large): the release may still
    /// be there (upstream's `ReleaseDownloadException`).
    #[error("{0}")]
    Failed(String),
}

impl FetchError {
    /// The error for a download of a `what` ("torrent", "nzb") answered
    /// with the HTTP status `status` and the `Retry-After` header
    /// `retry_after`, as upstream words it.
    pub(crate) fn from_status(what: &str, status: u16, retry_after: Option<&str>) -> Self {
        let message = format!("Downloading {what} failed: HTTP {status}");
        match status {
            404 | 410 => Self::Gone(message),
            429 => Self::TooManyRequests {
                message,
                retry_after: retry_after
                    .and_then(|seconds| seconds.trim().parse::<u64>().ok())
                    .map(Duration::from_secs),
            },
            _ => Self::Failed(message),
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
                FetchError::from_status("torrent", status, None),
                FetchError::Gone(format!("Downloading torrent failed: HTTP {status}")),
                "upstream's ReleaseUnavailableException"
            );
        }
        for status in [400, 401, 403, 500, 502, 503, 504] {
            assert!(
                matches!(
                    FetchError::from_status("nzb", status, None),
                    FetchError::Failed(_)
                ),
                "HTTP {status} may pass: the release isn't gone"
            );
        }
    }

    #[test]
    fn too_many_requests_keeps_the_wait_asked_for() {
        assert_eq!(
            FetchError::from_status("nzb", 429, Some(" 120 ")),
            FetchError::TooManyRequests {
                message: "Downloading nzb failed: HTTP 429".to_owned(),
                retry_after: Some(Duration::from_secs(120)),
            },
            "Retry-After in seconds"
        );
        for header in [None, Some("Wed, 21 Oct 2026 07:28:00 GMT"), Some("soon")] {
            assert!(
                matches!(
                    FetchError::from_status("torrent", 429, header),
                    FetchError::TooManyRequests {
                        retry_after: None,
                        ..
                    }
                ),
                "no wait read from {header:?}"
            );
        }
    }
}
