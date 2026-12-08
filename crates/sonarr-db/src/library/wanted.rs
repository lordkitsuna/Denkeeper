//! What upstream's Wanted lists (`wanted/missing`, `wanted/cutoff`) choose
//! from: every episode the display ordering numbers, with what filtering,
//! sorting and the cutoff check need (D16; the choosing is the API's).

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::PgPool;

#[derive(Debug, Clone, PartialEq)]
pub struct WantedCandidate {
    pub episode_id: i32,
    pub series_id: i32,
    pub season_number: i32,
    pub air_date: Option<NaiveDate>,
    pub air_date_utc: Option<DateTime<Utc>>,
    /// The series' runtime in minutes (upstream adds it to the air time).
    pub series_runtime: i32,
    pub last_search_time: Option<DateTime<Utc>>,
    pub episode_monitored: bool,
    pub series_monitored: bool,
    pub series_sort_title: String,
    pub quality_profile_id: i32,
    pub series_type: String,
    pub episode_file_id: Option<i32>,
    /// The file's stored `QualityModel`, when there is a file.
    pub file_quality: Option<serde_json::Value>,
}

impl WantedCandidate {
    /// When it aired: the UTC time, else the start of its air date (as
    /// `EpisodeView::aired_at`).
    pub fn aired_at(&self) -> Option<DateTime<Utc>> {
        self.air_date_utc.or_else(|| {
            self.air_date
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .map(|start| start.and_utc())
        })
    }
}

/// Episodes with a file (`with_file`) or without one.
pub async fn wanted_candidates(
    pool: &PgPool,
    with_file: bool,
) -> Result<Vec<WantedCandidate>, sqlx::Error> {
    sqlx::query_as!(
        WantedCandidate,
        r#"
        SELECT e.id AS episode_id, e.series_id, shown.season_number, e.air_date, e.air_date_utc,
               coalesce(s.runtime, 0) AS "series_runtime!", e.last_search_time,
               e.monitored AS episode_monitored, s.monitored AS series_monitored,
               s.sort_title AS series_sort_title, s.quality_profile_id, s.series_type,
               file.episode_file_id AS "episode_file_id?", file.quality AS "file_quality?"
        FROM episodes e
        JOIN series s ON s.id = e.series_id
        JOIN LATERAL (
            SELECT oe.season_number
            FROM ordering_entries oe
            JOIN orderings o ON o.id = oe.ordering_id AND o.is_display
            WHERE oe.episode_id = e.id
            ORDER BY oe.part LIMIT 1
        ) shown ON true
        LEFT JOIN LATERAL (
            SELECT c.episode_file_id, f.quality
            FROM episode_file_coverage c
            JOIN episode_files f ON f.id = c.episode_file_id
            WHERE c.episode_id = e.id
            ORDER BY c.part LIMIT 1
        ) file ON true
        WHERE (file.episode_file_id IS NOT NULL) = $1
        "#,
        with_file,
    )
    .fetch_all(pool)
    .await
}
