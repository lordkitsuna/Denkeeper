//! Stalled downloads (D187; Sonarr #958, Radarr #5407): with the setting
//! on, a download Denkeeper grabbed that hasn't moved for that many
//! minutes is failed as a failed download is: blocklisted, its history
//! recorded, removed from the client and searched for again as the
//! failed download handling settings say.
//!
//! Only time a download was watched counts (D192): the check reads only
//! the clients this poll read, and a client's clock starts over at its
//! first good poll after an error, a restart, a paused queue or being
//! disabled ([`watched_since_last_poll`]).

use chrono::{DateTime, TimeDelta, Utc};
use denkeeper_db::commands::command_names;
use denkeeper_db::downloads::{self, DownloadClientRow};
use denkeeper_db::sqlx::{self, PgPool};

/// A gap between two polls of up to this many minutes is never a pause:
/// a slow poll or a busy command queue isn't one.
const MIN_UNWATCHED_GAP_MINUTES: i64 = 5;

/// After a poll: the stalled downloads of `polled` (the clients the poll
/// just read) failed, each through its library's failed download
/// handling. Returns how many clients had one.
///
/// # Errors
/// The database's.
pub async fn fail_stalled(pool: &PgPool, polled: &[i32]) -> Result<usize, sqlx::Error> {
    if polled.is_empty() {
        return Ok(0);
    }
    let minutes = downloads::stalled_download_minutes(pool).await?;
    if minutes == 0 {
        return Ok(0);
    }
    let message = format!("Download stalled: no progress for {minutes} minutes");
    let clients = downloads::mark_stalled_downloads(pool, minutes, &message, polled).await?;
    for (client_id, library) in &clients {
        tracing::info!(client_id, %library, "failing stalled downloads");
        match library.as_str() {
            "movies" => {
                crate::downloads::movie_failed::process_failed_movies(pool, *client_id).await?;
            }
            "music" => {
                crate::downloads::music_failed::process_failed_music(pool, *client_id).await?;
            }
            _ => {
                crate::downloads::failed::process_failed(pool, *client_id).await?;
            }
        }
    }
    Ok(clients.len())
}

/// The longest gap between two polls of a client that still counts as
/// watching it: twice the poll's interval, and at least
/// [`MIN_UNWATCHED_GAP_MINUTES`].
///
/// # Errors
/// The database's.
pub async fn unwatched_gap(pool: &PgPool) -> Result<TimeDelta, sqlx::Error> {
    let interval = denkeeper_db::commands::scheduled_tasks(pool)
        .await?
        .into_iter()
        .find(|task| task.name == command_names::REFRESH_MONITORED_DOWNLOADS)
        .map_or(1, |task| task.interval_minutes);
    Ok(gap_for_interval(interval))
}

fn gap_for_interval(interval_minutes: i32) -> TimeDelta {
    let twice = i64::from(interval_minutes.max(1)).saturating_mul(2);
    TimeDelta::minutes(twice.max(MIN_UNWATCHED_GAP_MINUTES))
}

/// Whether `client`, as stored before this poll, was watched right up to
/// it: its last poll succeeded, at most `gap` before `now`. When not, the
/// poll restarts the client's stall clocks before the check, so time
/// nobody looked (a client that didn't answer, a stopped Denkeeper, a
/// paused queue, a disabled client) never counts as standing still.
#[must_use]
pub fn watched_since_last_poll(
    client: &DownloadClientRow,
    now: DateTime<Utc>,
    gap: TimeDelta,
) -> bool {
    client.poll_error.is_none() && client.polled_at.is_some_and(|at| now - at <= gap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_db::downloads::DownloadClientDefinition;
    use denkeeper_profiles::Library;

    fn client(polled_at: Option<DateTime<Utc>>, poll_error: Option<&str>) -> DownloadClientRow {
        DownloadClientRow {
            id: 1,
            library: Library::Series,
            link_id: 1,
            definition: DownloadClientDefinition {
                name: "Transmission".to_owned(),
                implementation: "Transmission".to_owned(),
                config_contract: "TransmissionSettings".to_owned(),
                settings: serde_json::Map::new(),
                enable: true,
                protocol: "torrent".to_owned(),
                priority: 1,
                remove_completed_downloads: false,
                remove_failed_downloads: true,
                tags: Vec::new(),
            },
            polled_at,
            poll_error: poll_error.map(str::to_owned),
        }
    }

    #[test]
    fn only_an_unbroken_run_of_good_polls_counts_as_watched() {
        let now = Utc::now();
        let gap = gap_for_interval(1);
        let minute_ago = Some(now - TimeDelta::minutes(1));
        assert!(
            watched_since_last_poll(&client(minute_ago, None), now, gap),
            "polled a minute ago"
        );
        assert!(
            !watched_since_last_poll(&client(None, None), now, gap),
            "never polled, or the first poll since the client was added"
        );
        assert!(
            !watched_since_last_poll(&client(minute_ago, Some("Unable to connect")), now, gap),
            "the first good poll after an error"
        );
        assert!(
            !watched_since_last_poll(&client(Some(now - TimeDelta::hours(3)), None), now, gap),
            "after a restart, a paused queue or being disabled"
        );
    }

    #[test]
    fn the_gap_follows_the_poll_interval() {
        assert_eq!(gap_for_interval(1), TimeDelta::minutes(5), "the minimum");
        assert_eq!(
            gap_for_interval(0),
            TimeDelta::minutes(5),
            "never below a minute"
        );
        assert_eq!(
            gap_for_interval(15),
            TimeDelta::minutes(30),
            "twice the interval"
        );
    }
}
