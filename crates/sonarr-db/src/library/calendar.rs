//! Episodes airing in a window, for upstream's calendar
//! (`EpisodeRepository.EpisodesBetweenDates`), numbered by the display
//! ordering (D16).

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// An episode in the window with what the calendar's filters read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarEntry {
    pub episode_id: i32,
    pub season_number: i32,
    /// The episode and its series are both monitored.
    pub monitored: bool,
    pub series_tags: Vec<i32>,
}

/// Episodes whose air time falls in `[start, end]`, in air order. Without
/// an air time, the start of the air date (UTC) counts.
pub async fn calendar_entries(
    pool: &PgPool,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<Vec<CalendarEntry>, sqlx::Error> {
    sqlx::query_as!(
        CalendarEntry,
        r#"
        SELECT e.id AS episode_id, shown.season_number,
               (e.monitored AND s.monitored) AS "monitored!",
               coalesce((SELECT array_agg(st.tag_id ORDER BY st.tag_id) FROM series_tags st
                         WHERE st.series_id = s.id), '{}') AS "series_tags!"
        FROM episodes e
        JOIN series s ON s.id = e.series_id
        JOIN LATERAL (
            SELECT oe.season_number
            FROM ordering_entries oe
            JOIN orderings o ON o.id = oe.ordering_id AND o.is_display
            WHERE oe.episode_id = e.id
            ORDER BY oe.part LIMIT 1
        ) shown ON true
        WHERE coalesce(e.air_date_utc, e.air_date::timestamp AT TIME ZONE 'UTC') BETWEEN $1 AND $2
        ORDER BY coalesce(e.air_date_utc, e.air_date::timestamp AT TIME ZONE 'UTC'), e.id
        "#,
        start,
        end,
    )
    .fetch_all(pool)
    .await
}
