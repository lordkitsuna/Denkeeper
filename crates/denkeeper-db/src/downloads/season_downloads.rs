//! The downloads a season's episode files came from (D257): what a move
//! of the season onto its season pack must wait for and later remove.

use sqlx::PgExecutor;

/// One episode file of the season with a download it was imported from.
/// An episode whose file came from two downloads (a repack over the
/// original) gives a row for each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeasonDownload {
    pub episode_id: i32,
    /// In the series' displayed numbering.
    pub episode_number: i32,
    pub tracked_download_id: i32,
    pub download_client_id: i32,
    pub download_id: String,
    pub protocol: String,
    pub title: String,
    /// The indexer it was grabbed from, by name, when known.
    pub indexer: Option<String>,
    /// The client no longer lists it.
    pub gone: bool,
}

/// The downloads the files of `series_id`'s season `season` (displayed
/// numbering, the main version's files) were imported from, by episode.
///
/// # Errors
/// The database's.
pub async fn season_file_downloads(
    executor: impl PgExecutor<'_>,
    series_id: i32,
    season: i32,
) -> Result<Vec<SeasonDownload>, sqlx::Error> {
    sqlx::query_as!(
        SeasonDownload,
        r#"
        SELECT e.id AS episode_id, e.display_episode_number AS "episode_number!",
               t.id AS tracked_download_id, t.download_client_id, t.download_id, t.protocol,
               t.title, t.indexer, (t.gone_at IS NOT NULL) AS "gone!"
        FROM episodes e
        JOIN download_files f ON f.episode_file_id = e.episode_file_id
        JOIN tracked_downloads t ON t.id = f.tracked_download_id
        WHERE e.series_id = $1 AND e.display_season_number = $2
          AND e.display_episode_number IS NOT NULL
        ORDER BY e.display_episode_number, t.id
        "#,
        series_id,
        season,
    )
    .fetch_all(executor)
    .await
}
