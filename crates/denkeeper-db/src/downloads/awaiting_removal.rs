//! Downloads waiting for removal (`awaitingRemoval`, migration 138):
//! nothing of them was imported, as none of their files was an upgrade.
//! They stay in the client until the user imports one anyway or removes
//! it, now or later; the later removal is kept on the row.

use chrono::DateTime;
use chrono::Utc;
use denkeeper_profiles::Library;
use serde_json::Value;
use sqlx::PgPool;

use crate::downloads::StatusMessage;
use crate::downloads::TrackedDownload;
use crate::downloads::TrackedState;
use crate::downloads::tracked_download;

/// When a download waiting for removal leaves its client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveLater {
    /// Once the client says it may go: its seed goal met (the client's
    /// `can_be_removed`, as for an imported download).
    SeedGoal,
    /// From this time on.
    After(DateTime<Utc>),
}

impl RemoveLater {
    /// The row's `remove_when` and `remove_after`.
    fn columns(later: Option<Self>) -> (Option<&'static str>, Option<DateTime<Utc>>) {
        match later {
            None => (None, None),
            Some(Self::SeedGoal) => (Some("seedGoal"), None),
            Some(Self::After(at)) => (Some("date"), Some(at)),
        }
    }

    /// Read back from the row; a value the column's check keeps out reads
    /// as none.
    fn from_columns(when: Option<&str>, after: Option<DateTime<Utc>>) -> Option<Self> {
        match (when, after) {
            (Some("seedGoal"), _) => Some(Self::SeedGoal),
            (Some("date"), Some(at)) => Some(Self::After(at)),
            _ => None,
        }
    }
}

/// A download waiting for removal, with what the queue page and the
/// health check show and what its removal reads.
#[derive(Debug, Clone, PartialEq)]
pub struct AwaitingRemoval {
    /// The tracked download's row.
    pub id: i32,
    pub client_id: i32,
    pub client_name: String,
    /// The library of the client copy tracking it.
    pub library: Library,
    pub download_id: String,
    pub title: String,
    pub series_id: Option<i32>,
    pub movie_id: Option<i32>,
    /// The series' or movie's title.
    pub item_title: Option<String>,
    /// When it started waiting.
    pub since: DateTime<Utc>,
    /// The later removal chosen; `None` waits until the user acts.
    pub remove_later: Option<RemoveLater>,
    /// Why nothing was imported, file by file.
    pub status_messages: Vec<StatusMessage>,
    /// The client's view at the last poll: its seed goal is met.
    pub can_be_removed: bool,
    /// Bytes left, by the client.
    pub remaining_size: i64,
    /// API v5's `QueueStatus` spelling of the client's status.
    pub client_status: String,
}

/// The downloads still in a client that wait for removal, `id` alone or
/// `client_id`'s only when given, longest waiting first.
async fn select(
    pool: &PgPool,
    id: Option<i32>,
    client_id: Option<i32>,
) -> Result<Vec<AwaitingRemoval>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT d.id, d.download_client_id, c.name AS client_name, c.library,
               d.download_id, d.title, d.series_id, d.movie_id,
               coalesce(s.title, m.title) AS "item_title?",
               d.awaiting_since AS "since!", d.remove_when, d.remove_after,
               d.status_messages, d.can_be_removed, d.remaining_size, d.client_status
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        LEFT JOIN series s ON s.id = d.series_id
        LEFT JOIN movies m ON m.id = d.movie_id
        WHERE d.gone_at IS NULL AND d.state = 'awaitingRemoval'
          AND ($1::integer IS NULL OR d.id = $1)
          AND ($2::integer IS NULL OR d.download_client_id = $2)
        ORDER BY d.awaiting_since, d.id
        "#,
        id,
        client_id,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| AwaitingRemoval {
            id: row.id,
            client_id: row.download_client_id,
            client_name: row.client_name,
            library: match row.library.as_str() {
                "movies" => Library::Movies,
                "music" => Library::Music,
                _ => Library::Series,
            },
            download_id: row.download_id,
            title: row.title,
            series_id: row.series_id,
            movie_id: row.movie_id,
            item_title: row.item_title,
            since: row.since,
            remove_later: RemoveLater::from_columns(row.remove_when.as_deref(), row.remove_after),
            // The column's CHECK keeps it an array; a malformed entry
            // shows as no messages, as the tracked download reader does.
            status_messages: serde_json::from_value::<Vec<StatusMessage>>(row.status_messages)
                .unwrap_or_default(),
            can_be_removed: row.can_be_removed,
            remaining_size: row.remaining_size,
            client_status: row.client_status,
        })
        .collect())
}

/// Every download waiting for removal, longest waiting first.
pub async fn awaiting_removals(pool: &PgPool) -> Result<Vec<AwaitingRemoval>, sqlx::Error> {
    select(pool, None, None).await
}

/// The tracked download `id`, if it waits for removal and is still in its
/// client.
pub async fn awaiting_removal(
    pool: &PgPool,
    id: i32,
) -> Result<Option<AwaitingRemoval>, sqlx::Error> {
    Ok(select(pool, Some(id), None).await?.into_iter().next())
}

/// `client_id`'s downloads waiting for removal: what its poll removes
/// when their time has come.
pub async fn awaiting_removals_of_client(
    pool: &PgPool,
    client_id: i32,
) -> Result<Vec<AwaitingRemoval>, sqlx::Error> {
    select(pool, None, Some(client_id)).await
}

/// Makes the tracked download `read`, as an import read it, wait for
/// removal with `messages` (why nothing was imported), status `warning`.
/// One that starts waiting gets the seed goal removal when
/// [`remove_awaiting_on_seed_goal`] is on; one already waiting keeps the
/// removal chosen for it. An import's outcome, so written only while the
/// row is as the import read it, as [`set_import_outcome`]: a queue
/// action since stands. False when it wasn't written.
///
/// [`set_import_outcome`]: crate::downloads::set_import_outcome
pub async fn set_awaiting_removal(
    executor: impl sqlx::PgExecutor<'_>,
    read: &TrackedDownload,
    messages: &[StatusMessage],
) -> Result<bool, sqlx::Error> {
    let messages: Value =
        serde_json::to_value(messages).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    let written = sqlx::query!(
        r#"
        UPDATE tracked_downloads
        SET state = 'awaitingRemoval', status = 'warning', status_messages = $2,
            remove_when = CASE
                WHEN state = 'awaitingRemoval' THEN remove_when
                WHEN (SELECT remove_awaiting_on_seed_goal FROM download_client_config
                      WHERE id = 1) THEN 'seedGoal'
            END,
            remove_after = CASE WHEN state = 'awaitingRemoval' THEN remove_after END
        WHERE id = $1 AND state = $3 AND gone_at IS NOT DISTINCT FROM $4
        "#,
        read.id,
        messages,
        // $3, $4: as the import read it.
        read.state.as_str(),
        read.gone_at,
    )
    .execute(executor)
    .await?
    .rows_affected()
        > 0;
    if !written {
        tracked_download::outcome_not_written(read, TrackedState::AwaitingRemoval);
    }
    Ok(written)
}

/// Sets when the tracked download `id`, waiting for removal, leaves its
/// client (`None`: it waits until the user acts). False when it no longer
/// waits or is gone from its client.
pub async fn set_remove_later(
    pool: &PgPool,
    id: i32,
    later: Option<RemoveLater>,
) -> Result<bool, sqlx::Error> {
    let (when, after) = RemoveLater::columns(later);
    let updated = sqlx::query!(
        r#"
        UPDATE tracked_downloads SET remove_when = $2, remove_after = $3
        WHERE id = $1 AND state = 'awaitingRemoval' AND gone_at IS NULL
        "#,
        id,
        when,
        after,
    )
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() > 0)
}

/// Whether a download that starts waiting for removal is removed once its
/// client's seed goal is met (Settings > Download Clients > Options;
/// off by default: it waits until the user acts).
pub async fn remove_awaiting_on_seed_goal<'e>(
    executor: impl sqlx::PgExecutor<'e>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT remove_awaiting_on_seed_goal FROM download_client_config WHERE id = 1"
    )
    .fetch_one(executor)
    .await
}

pub async fn save_remove_awaiting_on_seed_goal(
    pool: &PgPool,
    remove: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE download_client_config SET remove_awaiting_on_seed_goal = $1 WHERE id = 1",
        remove
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_removal_round_trips_through_its_columns() {
        let at: DateTime<Utc> = DateTime::from_timestamp(1_800_000_000, 0).expect("a date");
        for later in [
            None,
            Some(RemoveLater::SeedGoal),
            Some(RemoveLater::After(at)),
        ] {
            let (when, after) = RemoveLater::columns(later);
            assert_eq!(RemoveLater::from_columns(when, after), later, "{later:?}");
        }
        assert_eq!(
            RemoveLater::from_columns(Some("date"), None),
            None,
            "a date removal without its date"
        );
    }
}
