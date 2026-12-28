//! Adding a series: the user's choices kept until the first refresh and
//! scan are done (D18), and upstream's monitoring rules (`EpisodeMonitoredService`,
//! `EpisodeRepository.SetMonitored`) on our display ordering.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};

use crate::library::monitoring::display_ordering_kind;
use crate::library::series::SeriesStatus;

/// Sonarr's `MonitorTypes`, as v5 spells them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MonitorType {
    /// No `monitor` sent: upstream's older rules from the ignore flags.
    Unknown,
    All,
    Future,
    Missing,
    Existing,
    FirstSeason,
    LastSeason,
    /// Upstream's obsolete name for `lastSeason`.
    LatestSeason,
    Pilot,
    /// Aired in the last 90 days, or not yet.
    Recent,
    MonitorSpecials,
    UnmonitorSpecials,
    None,
    /// Leave episodes to the seasons' monitored flags.
    Skip,
}

/// A season's monitored flag as the client sent it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonChoice {
    pub season_number: i32,
    pub monitored: bool,
}

/// Everything about adding a series that needs its episodes to exist first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingAdd {
    pub monitor: MonitorType,
    #[serde(default)]
    pub ignore_episodes_with_files: bool,
    #[serde(default)]
    pub ignore_episodes_without_files: bool,
    /// Recorded for the search step; nothing searches yet.
    #[serde(default)]
    pub search_for_missing_episodes: bool,
    #[serde(default)]
    pub search_for_cutoff_unmet_episodes: bool,
    /// Empty: the provider's seasons, specials unmonitored.
    #[serde(default)]
    pub seasons: Vec<SeasonChoice>,
    /// Kind of the ordering to display (v5 `seasonType`); `official` when the
    /// series has no ordering of that kind.
    pub season_type: String,
}

/// One episode as the monitoring rules see it, numbered by the display
/// ordering; `season` is `None` for episodes it doesn't number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRow {
    pub episode_id: i32,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub air_date: Option<NaiveDate>,
    pub has_file: bool,
}

/// What applying a [`PendingAdd`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppliedAdd {
    pub monitored_episodes: usize,
    pub monitored_seasons: Vec<i32>,
    pub search_for_missing_episodes: bool,
    pub search_for_cutoff_unmet_episodes: bool,
}

/// Stores the choices for the first refresh and scan.
pub async fn set_pending_add(
    connection: &mut PgConnection,
    series_id: i32,
    pending: &PendingAdd,
) -> Result<(), sqlx::Error> {
    let value =
        serde_json::to_value(pending).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    sqlx::query!(
        "UPDATE series SET pending_add = $2 WHERE id = $1",
        series_id,
        value
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Whether the series still waits for its first refresh and scan to apply
/// the add.
pub async fn has_pending_add(pool: &PgPool, series_id: i32) -> Result<bool, sqlx::Error> {
    let pending = sqlx::query_scalar!(
        r#"SELECT pending_add IS NOT NULL AS "pending!" FROM series WHERE id = $1"#,
        series_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(pending.unwrap_or(false))
}

/// Applies and clears the series' pending add, if any (upstream's
/// `SeriesScannedHandler`). Call in a transaction after the first refresh
/// has written the episodes and orderings and the scan that follows has
/// recorded the files already in the folder: `existing` and `missing`, and
/// the ignore flags, read which episodes have a file. The series row is
/// locked, so two callers apply it once. `today` decides what has aired.
pub async fn apply_pending_add(
    connection: &mut PgConnection,
    series_id: i32,
    today: NaiveDate,
) -> Result<Option<AppliedAdd>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT pending_add, status AS "status: SeriesStatus" FROM series WHERE id = $1 FOR UPDATE"#,
        series_id
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let Some(value) = row.pending_add else {
        return Ok(None);
    };
    let pending: PendingAdd = match serde_json::from_value(value) {
        Ok(pending) => pending,
        Err(error) => {
            // Written by this program, so this is a bug; don't block refreshes on it.
            tracing::error!(series_id, %error, "unreadable pending add; dropped");
            clear_pending_add(connection, series_id).await?;
            return Ok(None);
        }
    };

    choose_display_ordering(connection, series_id, &pending.season_type).await?;
    let rows = monitor_rows(connection, series_id).await?;
    let mut seasons = display_seasons(connection, series_id).await?;
    if !pending.seasons.is_empty()
        || matches!(pending.monitor, MonitorType::Skip | MonitorType::Unknown)
    {
        for (number, monitored) in &mut seasons {
            *monitored = pending
                .seasons
                .iter()
                .find(|choice| choice.season_number == *number)
                .map_or(*number > 0, |choice| choice.monitored);
        }
    }
    let previous: HashSet<i32> = sqlx::query_scalar!(
        "SELECT id FROM episodes WHERE series_id = $1 AND monitored",
        series_id
    )
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .collect();
    let (episodes, seasons) =
        plan_monitoring(&pending, row.status, &rows, &seasons, &previous, today);
    let ids = write_monitoring(connection, series_id, &episodes, &seasons).await?;
    clear_pending_add(connection, series_id).await?;
    Ok(Some(AppliedAdd {
        monitored_episodes: ids.len(),
        monitored_seasons: seasons
            .iter()
            .filter(|(_, on)| *on)
            .map(|(number, _)| *number)
            .collect(),
        search_for_missing_episodes: pending.search_for_missing_episodes,
        search_for_cutoff_unmet_episodes: pending.search_for_cutoff_unmet_episodes,
    }))
}

/// Upstream's `SeasonPassController.UpdateAll` for one series: the
/// series' and seasons' flags as sent (episodes untouched), then, with a
/// `monitor`, upstream's `SetEpisodeMonitoredStatus` (`none` also
/// unmonitors the series; `skip` changes no episode). `false` when there
/// is no such series. Run inside the caller's transaction.
pub async fn apply_season_pass(
    connection: &mut PgConnection,
    series_id: i32,
    monitored: Option<bool>,
    season_flags: &[SeasonChoice],
    monitor: Option<MonitorType>,
    today: NaiveDate,
) -> Result<bool, sqlx::Error> {
    let status = sqlx::query_scalar!(
        r#"SELECT status AS "status: SeriesStatus" FROM series WHERE id = $1 FOR UPDATE"#,
        series_id
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some(status) = status else {
        return Ok(false);
    };
    let monitored = if monitor == Some(MonitorType::None) {
        Some(false)
    } else {
        monitored
    };
    if let Some(monitored) = monitored {
        sqlx::query!(
            "UPDATE series SET monitored = $2 WHERE id = $1",
            series_id,
            monitored
        )
        .execute(&mut *connection)
        .await?;
    }
    let numbers: Vec<i32> = season_flags
        .iter()
        .map(|choice| choice.season_number)
        .collect();
    let flags: Vec<bool> = season_flags.iter().map(|choice| choice.monitored).collect();
    write_season_flags(connection, series_id, &numbers, &flags).await?;
    let Some(monitor) = monitor.filter(|monitor| *monitor != MonitorType::Skip) else {
        return Ok(true);
    };
    let rows = monitor_rows(connection, series_id).await?;
    let seasons = display_seasons(connection, series_id).await?;
    let previous: HashSet<i32> = sqlx::query_scalar!(
        "SELECT id FROM episodes WHERE series_id = $1 AND monitored",
        series_id
    )
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .collect();
    let choices = PendingAdd {
        monitor,
        ignore_episodes_with_files: false,
        ignore_episodes_without_files: false,
        search_for_missing_episodes: false,
        search_for_cutoff_unmet_episodes: false,
        seasons: seasons
            .iter()
            .map(|(season_number, monitored)| SeasonChoice {
                season_number: *season_number,
                monitored: *monitored,
            })
            .collect(),
        season_type: String::new(),
    };
    let (episodes, seasons) = plan_monitoring(&choices, status, &rows, &seasons, &previous, today);
    write_monitoring(connection, series_id, &episodes, &seasons).await?;
    Ok(true)
}

/// Monitors exactly `episodes` of the series and sets the display
/// seasons' flags; the monitored ids.
async fn write_monitoring(
    connection: &mut PgConnection,
    series_id: i32,
    episodes: &BTreeSet<i32>,
    seasons: &[(i32, bool)],
) -> Result<Vec<i32>, sqlx::Error> {
    let ids: Vec<i32> = episodes.iter().copied().collect();
    sqlx::query!(
        "UPDATE episodes SET monitored = (id = ANY($2)) WHERE series_id = $1",
        series_id,
        &ids,
    )
    .execute(&mut *connection)
    .await?;
    let numbers: Vec<i32> = seasons.iter().map(|(number, _)| *number).collect();
    let flags: Vec<bool> = seasons.iter().map(|(_, monitored)| *monitored).collect();
    write_season_flags(connection, series_id, &numbers, &flags).await?;
    Ok(ids)
}

/// Sets display seasons' flags only (their episodes keep theirs).
async fn write_season_flags(
    connection: &mut PgConnection,
    series_id: i32,
    numbers: &[i32],
    flags: &[bool],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE ordering_seasons s SET monitored = wanted.monitored
        FROM unnest($2::int4[], $3::bool[]) AS wanted (season_number, monitored), orderings o
        WHERE o.id = s.ordering_id AND o.series_id = $1 AND o.is_display
          AND s.season_number = wanted.season_number
        "#,
        series_id,
        numbers,
        flags,
    )
    .execute(connection)
    .await?;
    Ok(())
}

async fn clear_pending_add(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE series SET pending_add = NULL WHERE id = $1",
        series_id
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Displays the first ordering of `kind`, if the series has one.
async fn choose_display_ordering(
    connection: &mut PgConnection,
    series_id: i32,
    kind: &str,
) -> Result<(), sqlx::Error> {
    if !display_ordering_kind(connection, series_id, kind).await? {
        tracing::info!(
            series_id,
            kind,
            "no ordering of the chosen season type; keeping the display ordering"
        );
    }
    Ok(())
}

async fn monitor_rows(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<Vec<MonitorRow>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT e.id, e.display_season_number AS season, e.display_episode_number AS episode,
               e.air_date, e.episode_file_id IS NOT NULL AS "has_file!"
        FROM episodes e
        WHERE e.series_id = $1
        "#,
        series_id
    )
    .fetch_all(connection)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| MonitorRow {
            episode_id: row.id,
            season: row.season,
            episode: row.episode,
            air_date: row.air_date,
            has_file: row.has_file,
        })
        .collect())
}

/// Seasons of the display ordering with their current flags, in order.
async fn display_seasons(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<Vec<(i32, bool)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT s.season_number, s.monitored FROM ordering_seasons s
        JOIN orderings o ON o.id = s.ordering_id AND o.is_display
        WHERE o.series_id = $1 ORDER BY s.season_number
        "#,
        series_id
    )
    .fetch_all(connection)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.season_number, row.monitored))
        .collect())
}

/// The episodes to monitor and every season's flag, by upstream's rules.
/// `seasons` holds the display seasons with the flags to start from (the
/// client's, for `skip` and `unknown`); `previous` the episodes monitored now.
#[must_use]
pub fn plan_monitoring(
    pending: &PendingAdd,
    status: SeriesStatus,
    rows: &[MonitorRow],
    seasons: &[(i32, bool)],
    previous: &HashSet<i32>,
    today: NaiveDate,
) -> (BTreeSet<i32>, Vec<(i32, bool)>) {
    let season_flag: HashMap<i32, bool> = seasons.iter().copied().collect();
    let in_monitored_season = |row: &MonitorRow| {
        row.season
            .is_some_and(|season| season_flag.get(&season).copied().unwrap_or(false))
    };

    match pending.monitor {
        MonitorType::Skip => {
            let episodes = rows
                .iter()
                .filter(|row| in_monitored_season(row))
                .map(|row| row.episode_id)
                .collect();
            return (episodes, seasons.to_vec());
        }
        MonitorType::Unknown => return legacy(pending, rows, seasons, today),
        _ => {}
    }

    let first = seasons
        .iter()
        .map(|(number, _)| *number)
        .filter(|number| *number > 0)
        .min()
        .unwrap_or(0);
    let last = seasons.iter().map(|(number, _)| *number).max().unwrap_or(0);
    let regular = |row: &MonitorRow| row.season.is_some_and(|season| season > 0);
    let aired_on_or_after =
        |row: &MonitorRow, date: NaiveDate| row.air_date.is_none_or(|aired| aired >= date);
    let recent_cutoff = today - chrono::TimeDelta::days(90);
    let episodes: BTreeSet<i32> = rows
        .iter()
        .filter(|row| match pending.monitor {
            MonitorType::MonitorSpecials => {
                row.season == Some(0) || previous.contains(&row.episode_id)
            }
            MonitorType::UnmonitorSpecials => {
                row.season != Some(0) && previous.contains(&row.episode_id)
            }
            MonitorType::None | MonitorType::Skip | MonitorType::Unknown => false,
            MonitorType::All => regular(row),
            MonitorType::Future => regular(row) && aired_on_or_after(row, today),
            MonitorType::Missing => regular(row) && !row.has_file,
            MonitorType::Existing => regular(row) && row.has_file,
            MonitorType::Pilot => {
                regular(row) && row.season == Some(first) && row.episode == Some(1)
            }
            MonitorType::FirstSeason => regular(row) && row.season == Some(first),
            MonitorType::LastSeason | MonitorType::LatestSeason => {
                regular(row) && row.season == Some(last)
            }
            MonitorType::Recent => regular(row) && aired_on_or_after(row, recent_cutoff),
        })
        .map(|row| row.episode_id)
        .collect();

    let with_monitored: HashSet<i32> = rows
        .iter()
        .filter(|row| episodes.contains(&row.episode_id))
        .filter_map(|row| row.season)
        .collect();
    let keeps_airing = matches!(status, SeriesStatus::Continuing | SeriesStatus::Upcoming);
    let flags = seasons
        .iter()
        .map(|(number, _)| {
            let number = *number;
            let monitored = if number > 0
                && number == last
                && (pending.monitor == MonitorType::All
                    || (pending.monitor == MonitorType::Future && keeps_airing))
            {
                true
            } else if number == first && pending.monitor == MonitorType::Pilot {
                false
            } else {
                with_monitored.contains(&number)
            };
            (number, monitored)
        })
        .collect();
    (episodes, flags)
}

/// Upstream's `LegacySetEpisodeMonitoredStatus`, for clients that send no
/// `monitor`.
fn legacy(
    pending: &PendingAdd,
    rows: &[MonitorRow],
    seasons: &[(i32, bool)],
    today: NaiveDate,
) -> (BTreeSet<i32>, Vec<(i32, bool)>) {
    let season_flag: HashMap<i32, bool> = seasons.iter().copied().collect();
    let episodes: BTreeSet<i32> = rows
        .iter()
        .filter(|row| {
            let wanted = if row.has_file {
                !pending.ignore_episodes_with_files
            } else if row.air_date.is_some_and(|aired| aired < today) {
                !pending.ignore_episodes_without_files
            } else {
                true
            };
            wanted
                && row
                    .season
                    .is_some_and(|season| season_flag.get(&season).copied().unwrap_or(false))
        })
        .map(|row| row.episode_id)
        .collect();
    let last = seasons.iter().map(|(number, _)| *number).max().unwrap_or(0);
    let flags = seasons
        .iter()
        .map(|(number, monitored)| {
            let none_monitored = rows
                .iter()
                .filter(|row| row.season == Some(*number))
                .all(|row| !episodes.contains(&row.episode_id));
            (*number, *monitored && !(*number < last && none_monitored))
        })
        .collect();
    (episodes, flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 1, day).unwrap()
    }

    /// Specials 0x1; season 1: 1x1 (file), 1x2; season 2: 2x1 aired, 2x2 not yet;
    /// episode 99 not numbered by the display ordering.
    fn rows() -> Vec<MonitorRow> {
        let row = |id, season, episode, day: Option<u32>, has_file| MonitorRow {
            episode_id: id,
            season,
            episode,
            air_date: day.map(date),
            has_file,
        };
        vec![
            row(1, Some(0), Some(1), Some(1), false),
            row(11, Some(1), Some(1), Some(2), true),
            row(12, Some(1), Some(2), Some(3), false),
            row(21, Some(2), Some(1), Some(10), false),
            row(22, Some(2), Some(2), Some(30), false),
            row(99, None, None, None, false),
        ]
    }

    const SEASONS: &[(i32, bool)] = &[(0, true), (1, true), (2, true)];

    fn plan(monitor: MonitorType, status: SeriesStatus) -> (Vec<i32>, Vec<(i32, bool)>) {
        let pending = PendingAdd {
            monitor,
            ignore_episodes_with_files: false,
            ignore_episodes_without_files: false,
            search_for_missing_episodes: false,
            search_for_cutoff_unmet_episodes: false,
            seasons: Vec::new(),
            season_type: "official".to_owned(),
        };
        let previous: HashSet<i32> = [1, 11, 12].into_iter().collect();
        let (episodes, seasons) =
            plan_monitoring(&pending, status, &rows(), SEASONS, &previous, date(20));
        (episodes.into_iter().collect(), seasons)
    }

    #[test]
    fn upstream_monitor_types() {
        use MonitorType as M;
        use SeriesStatus::Ended;
        let on = |list: &[i32]| list.to_vec();
        assert_eq!(plan(M::All, Ended).0, on(&[11, 12, 21, 22]));
        assert_eq!(plan(M::Future, Ended).0, on(&[22]));
        assert_eq!(plan(M::Missing, Ended).0, on(&[12, 21, 22]));
        assert_eq!(plan(M::Existing, Ended).0, on(&[11]));
        assert_eq!(plan(M::Pilot, Ended).0, on(&[11]));
        assert_eq!(plan(M::FirstSeason, Ended).0, on(&[11, 12]));
        assert_eq!(plan(M::LastSeason, Ended).0, on(&[21, 22]));
        assert_eq!(plan(M::LatestSeason, Ended).0, on(&[21, 22]));
        assert_eq!(plan(M::None, Ended).0, on(&[]));
        assert_eq!(plan(M::MonitorSpecials, Ended).0, on(&[1, 11, 12]));
        assert_eq!(plan(M::UnmonitorSpecials, Ended).0, on(&[11, 12]));
        // Recent: aired in the last 90 days or not yet (all of these).
        assert_eq!(plan(M::Recent, Ended).0, on(&[11, 12, 21, 22]));
    }

    #[test]
    fn season_flags_follow_upstream() {
        use MonitorType as M;
        use SeriesStatus::{Continuing, Ended};
        assert_eq!(
            plan(M::All, Ended).1,
            vec![(0, false), (1, true), (2, true)]
        );
        // Pilot: the first season stays unmonitored though its pilot is monitored.
        assert_eq!(
            plan(M::Pilot, Ended).1,
            vec![(0, false), (1, false), (2, false)]
        );
        assert_eq!(
            plan(M::Existing, Ended).1,
            vec![(0, false), (1, true), (2, false)]
        );
        // Future monitors the last season only while the show keeps airing.
        assert_eq!(
            plan(M::Future, Continuing).1,
            vec![(0, false), (1, false), (2, true)]
        );
        assert_eq!(
            plan(M::Future, Ended).1,
            vec![(0, false), (1, false), (2, true)]
        );
        assert_eq!(
            plan(M::None, Ended).1,
            vec![(0, false), (1, false), (2, false)]
        );
    }

    #[test]
    fn skip_and_legacy_use_the_season_flags() {
        let mut pending = PendingAdd {
            monitor: MonitorType::Skip,
            ignore_episodes_with_files: false,
            ignore_episodes_without_files: false,
            search_for_missing_episodes: false,
            search_for_cutoff_unmet_episodes: false,
            seasons: Vec::new(),
            season_type: "official".to_owned(),
        };
        let seasons = [(0, false), (1, false), (2, true)];
        let (episodes, flags) = plan_monitoring(
            &pending,
            SeriesStatus::Ended,
            &rows(),
            &seasons,
            &HashSet::new(),
            date(20),
        );
        assert_eq!(episodes.into_iter().collect::<Vec<_>>(), vec![21, 22]);
        assert_eq!(flags, seasons.to_vec());

        pending.monitor = MonitorType::Unknown;
        pending.ignore_episodes_without_files = true;
        let seasons = [(0, false), (1, true), (2, true)];
        let (episodes, flags) = plan_monitoring(
            &pending,
            SeriesStatus::Ended,
            &rows(),
            &seasons,
            &HashSet::new(),
            date(20),
        );
        // Aired without a file: ignored. With a file or not aired: monitored.
        assert_eq!(episodes.into_iter().collect::<Vec<_>>(), vec![11, 22]);
        assert_eq!(flags, vec![(0, false), (1, true), (2, true)]);
    }
}
