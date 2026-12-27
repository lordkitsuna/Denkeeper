//! Indexer back-off around every indexer request (upstream's
//! `IndexerStatusService` calls in `HttpIndexerBase.FetchReleases`; D26).

use std::sync::OnceLock;

use chrono::{DateTime, Duration, Utc};
use denkeeper_db::indexers::{self, Failure, IndexerRow};
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::FetchError;
use denkeeper_indexers::IndexerError;

/// Upstream's `MinimumTimeSinceStartup`.
const STARTUP_GRACE_MINUTES: i64 = 15;

fn started() -> &'static OnceLock<DateTime<Utc>> {
    static STARTED: OnceLock<DateTime<Utc>> = OnceLock::new();
    &STARTED
}

/// Notes the server's start, for the gentler back-off just after it.
pub fn mark_started() {
    let _ = started().set(Utc::now());
}

pub(crate) fn in_startup_grace(now: DateTime<Utc>) -> bool {
    started()
        .get()
        .is_some_and(|started| *started + Duration::minutes(STARTUP_GRACE_MINUTES) > now)
}

/// The rows whose indexer may be asked now; a status that can't be read
/// lets every indexer through (logged).
pub async fn available(pool: &PgPool, rows: Vec<IndexerRow>) -> Vec<IndexerRow> {
    let now = Utc::now();
    let statuses = match indexers::indexer_statuses(pool).await {
        Ok(statuses) => statuses,
        Err(error) => {
            tracing::warn!(%error, "indexer statuses unreadable");
            return rows;
        }
    };
    rows.into_iter()
        .filter(|row| {
            let resting = statuses
                .iter()
                .find(|status| status.indexer_id == row.id)
                .is_some_and(|status| !status.available(now));
            if resting {
                tracing::debug!(indexer = %row.definition.name, "indexer is backing off");
            }
            !resting
        })
        .collect()
}

/// When the indexer `indexer_id` rests till, while it rests (upstream's
/// `GetBlockedProviders`, which a pushed release's
/// `BlockedIndexerSpecification` reads); `None` for no indexer (id 0) or
/// a status that can't be read (logged).
pub async fn blocked_till(pool: &PgPool, indexer_id: i32) -> Option<DateTime<Utc>> {
    if indexer_id <= 0 {
        return None;
    }
    let now = Utc::now();
    let statuses = match indexers::indexer_statuses(pool).await {
        Ok(statuses) => statuses,
        Err(error) => {
            tracing::warn!(%error, "indexer statuses unreadable");
            return None;
        }
    };
    statuses
        .into_iter()
        .find(|status| status.indexer_id == indexer_id)
        .filter(|status| !status.available(now))
        .and_then(|status| status.disabled_till)
}

/// How a failed request counts: request limits rest an hour at least;
/// a settings problem isn't the indexer's failure, and a failure a search
/// run remembered was counted when it happened (D192).
fn failure_of(error: &IndexerError, now: DateTime<Utc>) -> Option<Failure> {
    let limited = matches!(error, IndexerError::RequestLimit(_))
        || matches!(error, IndexerError::Http { status: 429, .. });
    match error {
        IndexerError::Settings(_) | IndexerError::Remembered(_) => None,
        _ => Some(Failure {
            minimum_back_off: if limited {
                Duration::hours(1)
            } else {
                Duration::zero()
            },
            escalate: true,
            startup_grace: in_startup_grace(now),
        }),
    }
}

/// What is kept of a failure for the health check, its API and its
/// notifications: the error without URLs past their host, keys, passkeys
/// and alike (D192). The indexer's own key is already gone
/// (`Indexer` cleanses its errors); this catches what reaches here
/// otherwise.
fn stored_reason(error: &IndexerError) -> String {
    denkeeper_indexers::cleanse_message(&error.to_string(), &[])
}

/// Records a request's outcome; database errors are logged, never fatal.
pub async fn record<T>(
    pool: &PgPool,
    indexer_id: i32,
    name: &str,
    outcome: &Result<T, IndexerError>,
) {
    let recorded = match outcome {
        Ok(_) => indexers::record_indexer_success(pool, indexer_id).await,
        Err(error) => match failure_of(error, Utc::now()) {
            Some(failure) => {
                let reason = stored_reason(error);
                indexers::record_indexer_failure(pool, indexer_id, failure, &reason)
                    .await
                    .map(|status| {
                        if let Some(till) = status.and_then(|status| status.disabled_till) {
                            tracing::warn!(indexer = %name, %till, "indexer backing off");
                        }
                    })
            }
            None => Ok(()),
        },
    };
    if let Err(error) = recorded {
        tracing::warn!(indexer = %name, %error, "indexer status not recorded");
    }
}

/// How a failed fetch of a grabbed release's torrent or NZB counts
/// (upstream's `DownloadService.DownloadReport`): a release the indexer
/// says is gone (404, 410) isn't the indexer's failure; a 429 rests at
/// least the `Retry-After` it gave (upstream's `RecordFailure` with it).
fn fetch_failure_of(error: &FetchError, now: DateTime<Utc>) -> Option<Failure> {
    let minimum_back_off = match error {
        FetchError::Gone(_) => return None,
        FetchError::TooManyRequests {
            retry_after: Some(wait),
            ..
        } => Duration::from_std(*wait).unwrap_or(Duration::MAX),
        FetchError::TooManyRequests { .. } | FetchError::Failed(_) => Duration::zero(),
    };
    Some(Failure {
        minimum_back_off,
        escalate: true,
        startup_grace: in_startup_grace(now),
    })
}

/// Records how fetching a grabbed release's torrent or NZB from the
/// indexer `indexer_id` went, as upstream's `DownloadReport` does: a
/// failure puts the indexer in back-off ([`fetch_failure_of`]), a success
/// counts as one. Nothing for a release of no indexer (id 0, a pushed
/// one); database errors are logged, never fatal.
pub async fn record_fetch(pool: &PgPool, indexer_id: i32, outcome: Result<(), &FetchError>) {
    if indexer_id <= 0 {
        return;
    }
    let recorded = match outcome {
        Ok(()) => indexers::record_indexer_success(pool, indexer_id).await,
        Err(error) => match fetch_failure_of(error, Utc::now()) {
            Some(failure) => {
                let reason = denkeeper_indexers::cleanse_message(&error.to_string(), &[]);
                indexers::record_indexer_failure(pool, indexer_id, failure, &reason)
                    .await
                    .map(|status| {
                        if let Some(till) = status.and_then(|status| status.disabled_till) {
                            tracing::warn!(indexer_id, %till, "indexer backing off after a grab's fetch failed");
                        }
                    })
            }
            None => Ok(()),
        },
    };
    if let Err(error) = recorded {
        tracing::warn!(indexer_id, %error, "indexer status not recorded");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grabs_fetch_failure_counts_unless_the_release_is_gone() {
        let now = Utc::now();
        assert_eq!(
            fetch_failure_of(&FetchError::Gone("HTTP 404".to_owned()), now),
            None,
            "a release gone isn't the indexer's failure"
        );
        let failed = fetch_failure_of(&FetchError::Failed("HTTP 503".to_owned()), now)
            .expect("a 5xx counts");
        assert_eq!(failed.minimum_back_off, Duration::zero());
        assert!(failed.escalate, "escalates as upstream's RecordFailure");
        let limited = fetch_failure_of(
            &FetchError::TooManyRequests {
                message: "HTTP 429".to_owned(),
                retry_after: Some(std::time::Duration::from_secs(600)),
            },
            now,
        )
        .expect("a 429 counts");
        assert_eq!(limited.minimum_back_off, Duration::minutes(10));
        let unsaid = fetch_failure_of(
            &FetchError::TooManyRequests {
                message: "HTTP 429".to_owned(),
                retry_after: None,
            },
            now,
        )
        .expect("a 429 counts");
        assert_eq!(
            unsaid.minimum_back_off,
            Duration::zero(),
            "no wait asked for: the usual back-off"
        );
    }

    #[test]
    fn limits_rest_longer_and_settings_dont_count() {
        let now = Utc::now();
        let limit =
            failure_of(&IndexerError::RequestLimit("slow down".to_owned()), now).expect("counts");
        assert_eq!(limit.minimum_back_off, Duration::hours(1));
        let too_many = failure_of(
            &IndexerError::Http {
                status: 429,
                message: "Too Many Requests".to_owned(),
            },
            now,
        )
        .expect("counts");
        assert_eq!(too_many.minimum_back_off, Duration::hours(1));
        let down =
            failure_of(&IndexerError::Unavailable("timeout".to_owned()), now).expect("counts");
        assert_eq!(down.minimum_back_off, Duration::zero());
        assert!(
            failure_of(&IndexerError::Settings("bad".to_owned()), now).is_none(),
            "a settings error is the user's to fix, not an indexer failure"
        );
        let remembered = IndexerError::Remembered(Box::new(IndexerError::Unavailable(
            "The request timed out".to_owned(),
        )));
        assert!(
            failure_of(&remembered, now).is_none(),
            "counted once, when it happened (D192)"
        );
    }

    #[test]
    fn stored_reasons_hold_no_secrets() {
        let reason = stored_reason(&IndexerError::Feed(
            "Torznab error detected: https://tracker.example/announce/0f1e2d3c refused, passkey=0f1e2d3c"
                .to_owned(),
        ));
        assert_eq!(
            reason,
            "Torznab error detected: https://tracker.example/(removed) refused, passkey=(removed)"
        );
        assert!(!reason.contains("0f1e2d3c"), "{reason}");
        let http = stored_reason(&IndexerError::Http {
            status: 403,
            message: "Forbidden".to_owned(),
        });
        assert_eq!(http, "HTTP 403: Forbidden", "nothing to remove");
    }
}
