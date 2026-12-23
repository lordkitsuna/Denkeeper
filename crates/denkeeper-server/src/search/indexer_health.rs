//! Indexer back-off around every indexer request (upstream's
//! `IndexerStatusService` calls in `HttpIndexerBase.FetchReleases`; D26).

use std::sync::OnceLock;

use chrono::{DateTime, Duration, Utc};
use denkeeper_db::indexers::{self, Failure, IndexerRow};
use denkeeper_db::sqlx::PgPool;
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

/// How a failed request counts: request limits rest an hour at least;
/// a settings problem isn't the indexer's failure.
fn failure_of(error: &IndexerError, now: DateTime<Utc>) -> Option<Failure> {
    let limited = matches!(error, IndexerError::RequestLimit(_))
        || matches!(error, IndexerError::Http { status: 429, .. });
    match error {
        IndexerError::Settings(_) => None,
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
                indexers::record_indexer_failure(pool, indexer_id, failure, &error.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(failure_of(&IndexerError::Settings("bad".to_owned()), now).is_none());
    }
}
