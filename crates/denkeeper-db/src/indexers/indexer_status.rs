//! Indexer back-off (upstream's `ProviderStatusServiceBase` with
//! `EscalationBackOff`; D26). The arithmetic is pure; the rows change in a
//! transaction that locks the indexer's row.

use chrono::{DateTime, Duration, Utc};
use sqlx::{Connection, PgPool};

/// Seconds an indexer rests at each escalation level.
pub const BACK_OFF_PERIODS: [i64; 10] = [
    0,
    60,
    5 * 60,
    15 * 60,
    30 * 60,
    60 * 60,
    3 * 60 * 60,
    6 * 60 * 60,
    12 * 60 * 60,
    24 * 60 * 60,
];

const MAXIMUM_LEVEL: i32 = 9;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexerStatus {
    pub indexer_id: i32,
    pub initial_failure: Option<DateTime<Utc>>,
    pub most_recent_failure: Option<DateTime<Utc>>,
    pub escalation_level: i32,
    pub disabled_till: Option<DateTime<Utc>>,
    /// The last failed request's error (D191), kept while the indexer
    /// rests; the health check says it.
    pub last_failure: Option<String>,
}

/// How much of an error [`record_indexer_failure`] keeps.
const MAX_FAILURE_LENGTH: usize = 300;

/// How a failure counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    /// Rest at least this long (request limits: an hour); zero for none.
    pub minimum_back_off: Duration,
    /// Raise the level (upstream doesn't for connection failures).
    pub escalate: bool,
    /// The server started less than 15 minutes ago: no escalation, and at
    /// most 5 minutes of rest unless a minimum asks for more.
    pub startup_grace: bool,
}

fn period(level: i32) -> Duration {
    let level = usize::try_from(level.clamp(0, MAXIMUM_LEVEL)).unwrap_or(0);
    Duration::seconds(BACK_OFF_PERIODS[level])
}

impl IndexerStatus {
    /// Usable now: not resting.
    #[must_use]
    pub fn available(&self, now: DateTime<Utc>) -> bool {
        self.disabled_till.is_none_or(|till| till <= now)
    }

    /// Upstream's `RecordFailure` (its grace period after the first
    /// failure is zero, so it never applies).
    #[must_use]
    pub fn after_failure(&self, now: DateTime<Utc>, failure: Failure) -> Self {
        let mut next = self.clone();
        let mut escalate = failure.escalate;
        next.most_recent_failure = Some(now);
        if next.escalation_level == 0 {
            next.initial_failure = Some(now);
            next.escalation_level = 1;
            escalate = false;
        }
        if escalate && !failure.startup_grace {
            next.escalation_level = (next.escalation_level + 1).min(MAXIMUM_LEVEL);
        }
        if failure.minimum_back_off > Duration::zero() {
            while next.escalation_level < MAXIMUM_LEVEL
                && period(next.escalation_level) < failure.minimum_back_off
            {
                next.escalation_level += 1;
            }
        }
        let mut till = now + period(next.escalation_level);
        if failure.startup_grace && failure.minimum_back_off == Duration::zero() {
            till = till.min(now + Duration::seconds(BACK_OFF_PERIODS[2]));
        }
        next.disabled_till = Some(till);
        next
    }

    /// Upstream's `RecordSuccess`: one level down and usable again.
    #[must_use]
    pub fn after_success(&self) -> Self {
        let mut next = self.clone();
        if next.escalation_level > 0 {
            next.escalation_level -= 1;
            next.disabled_till = None;
            next.last_failure = None;
        }
        next
    }
}

pub async fn indexer_statuses(pool: &PgPool) -> Result<Vec<IndexerStatus>, sqlx::Error> {
    sqlx::query_as!(
        IndexerStatus,
        r#"
        SELECT indexer_id, initial_failure, most_recent_failure, escalation_level, disabled_till,
               last_failure
        FROM indexer_status ORDER BY indexer_id
        "#
    )
    .fetch_all(pool)
    .await
}

/// Applies `change` to the indexer's status under a row lock. Nothing for
/// an indexer that no longer exists.
async fn change_status(
    pool: &PgPool,
    indexer_id: i32,
    change: impl FnOnce(&IndexerStatus) -> IndexerStatus,
) -> Result<Option<IndexerStatus>, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM indexers WHERE id = $1 FOR UPDATE) AS "exists!""#,
        indexer_id
    )
    .fetch_one(&mut *transaction)
    .await?;
    if !exists {
        return Ok(None);
    }
    let current = sqlx::query_as!(
        IndexerStatus,
        r#"
        SELECT indexer_id, initial_failure, most_recent_failure, escalation_level, disabled_till,
               last_failure
        FROM indexer_status WHERE indexer_id = $1
        "#,
        indexer_id
    )
    .fetch_optional(&mut *transaction)
    .await?
    .unwrap_or(IndexerStatus {
        indexer_id,
        ..IndexerStatus::default()
    });
    let next = change(&current);
    if next != current {
        sqlx::query!(
            r#"
            INSERT INTO indexer_status (indexer_id, initial_failure, most_recent_failure,
                                        escalation_level, disabled_till, last_failure)
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (indexer_id) DO UPDATE
            SET initial_failure = EXCLUDED.initial_failure,
                most_recent_failure = EXCLUDED.most_recent_failure,
                escalation_level = EXCLUDED.escalation_level,
                disabled_till = EXCLUDED.disabled_till,
                last_failure = EXCLUDED.last_failure
            "#,
            indexer_id,
            next.initial_failure,
            next.most_recent_failure,
            next.escalation_level,
            next.disabled_till,
            next.last_failure,
        )
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    Ok(Some(next))
}

/// Records a failed request and its error (`reason`, cut to
/// [`MAX_FAILURE_LENGTH`] characters); returns the new status.
pub async fn record_indexer_failure(
    pool: &PgPool,
    indexer_id: i32,
    failure: Failure,
    reason: &str,
) -> Result<Option<IndexerStatus>, sqlx::Error> {
    let now = Utc::now();
    let reason: String = reason.trim().chars().take(MAX_FAILURE_LENGTH).collect();
    change_status(pool, indexer_id, |status| IndexerStatus {
        last_failure: Some(reason).filter(|reason| !reason.is_empty()),
        ..status.after_failure(now, failure)
    })
    .await
}

pub async fn record_indexer_success(pool: &PgPool, indexer_id: i32) -> Result<(), sqlx::Error> {
    change_status(pool, indexer_id, IndexerStatus::after_success).await?;
    Ok(())
}

/// The newest release an indexer copy's RSS feed gave at its last sync
/// (upstream's `LastRssSyncReleaseInfo`; D192), where the next sync
/// stops paging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RssSyncRelease {
    pub publish_date: DateTime<Utc>,
    pub guid: String,
}

/// The indexer's [`RssSyncRelease`]; `None` before its first sync.
pub async fn last_rss_release(
    pool: &PgPool,
    indexer_id: i32,
) -> Result<Option<RssSyncRelease>, sqlx::Error> {
    sqlx::query_as!(
        RssSyncRelease,
        "SELECT publish_date, guid FROM indexer_rss_marks WHERE indexer_id = $1",
        indexer_id
    )
    .fetch_optional(pool)
    .await
}

/// Keeps `release` as the indexer's [`RssSyncRelease`], replacing the
/// last; nothing for an indexer that no longer exists.
pub async fn record_rss_release(
    pool: &PgPool,
    indexer_id: i32,
    release: &RssSyncRelease,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO indexer_rss_marks (indexer_id, publish_date, guid)
         SELECT $1::integer, $2::timestamptz, $3::text
         WHERE EXISTS (SELECT 1 FROM indexers WHERE id = $1)
         ON CONFLICT (indexer_id) DO UPDATE
         SET publish_date = EXCLUDED.publish_date, guid = EXCLUDED.guid, updated_at = now()",
        indexer_id,
        release.publish_date,
        release.guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Failure = Failure {
        minimum_back_off: Duration::zero(),
        escalate: true,
        startup_grace: false,
    };

    #[test]
    fn failures_escalate_and_successes_step_down() {
        let now = Utc::now();
        let first = IndexerStatus::default().after_failure(now, PLAIN);
        assert_eq!(
            first.escalation_level, 1,
            "the first failure doesn't escalate"
        );
        assert_eq!(first.disabled_till, Some(now + Duration::minutes(1)));
        assert!(
            !first.available(now),
            "a failed indexer is disabled at once: {first:?}"
        );
        assert!(
            first.available(now + Duration::minutes(1)),
            "a failed indexer is back when its back-off ends: {first:?}"
        );
        let second = first.after_failure(now, PLAIN);
        assert_eq!(second.escalation_level, 2);
        assert_eq!(second.disabled_till, Some(now + Duration::minutes(5)));
        assert_eq!(second.initial_failure, first.initial_failure, "kept");
        let calmer = second.after_success();
        assert_eq!(calmer.escalation_level, 1);
        assert_eq!(calmer.disabled_till, None);
        let mut status = IndexerStatus::default();
        for _ in 0..20 {
            status = status.after_failure(now, PLAIN);
        }
        assert_eq!(status.escalation_level, 9, "capped");
        assert_eq!(status.disabled_till, Some(now + Duration::hours(24)));
    }

    #[test]
    fn request_limits_rest_an_hour_and_startup_is_gentle() {
        let now = Utc::now();
        let limited = IndexerStatus::default().after_failure(
            now,
            Failure {
                minimum_back_off: Duration::hours(1),
                ..PLAIN
            },
        );
        assert_eq!(limited.escalation_level, 5);
        assert_eq!(limited.disabled_till, Some(now + Duration::hours(1)));
        let mut early = IndexerStatus {
            escalation_level: 8,
            ..IndexerStatus::default()
        };
        early = early.after_failure(
            now,
            Failure {
                startup_grace: true,
                ..PLAIN
            },
        );
        assert_eq!(early.escalation_level, 8, "no escalation at startup");
        assert_eq!(
            early.disabled_till,
            Some(now + Duration::minutes(5)),
            "capped at 5 minutes"
        );
    }
}
