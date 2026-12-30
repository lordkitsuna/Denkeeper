//! What the download folder cleanup (D15) reads: each tracked download's
//! import outcome, and where the library's files are.

use sqlx::PgPool;

use crate::downloads::TrackedState;

/// A tracked download the client still lists, and what became of its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    pub download_id: String,
    pub state: TrackedState,
    /// Its series, movie or artist is still in the library (deleting
    /// one clears it).
    pub has_item: bool,
    /// Files imported from it.
    pub imported: i64,
    /// Of those, files whose episode, movie or track file, or extra
    /// version's file (D186), is still in the library (an upgrade or a
    /// deletion clears the link), or whose track file a music library
    /// reset forgot (D217): their files most likely still are there.
    pub in_library: i64,
    /// Denkeeper grabbed it: the row has a grab time (a grab, or the grab
    /// read back from the history, D205). A download the poll only
    /// matched by its title has none.
    pub grabbed: bool,
}

/// The outcome of every download of `client_id` the client still lists.
/// One whose files' records are gone but whose import the history shows
/// counts as imported and in the library (the audit's I2).
pub async fn download_outcomes(
    pool: &PgPool,
    client_id: i32,
) -> Result<Vec<DownloadOutcome>, sqlx::Error> {
    sqlx::query_as!(
        DownloadOutcome,
        r#"
        WITH outcome AS (
            SELECT t.download_id, t.state,
                   num_nonnulls(t.series_id, t.movie_id, t.artist_id) > 0 AS has_item,
                   count(*) FILTER (WHERE f.state = 'imported') AS imported,
                   count(*) FILTER (WHERE f.state = 'imported'
                                      AND (num_nonnulls(f.episode_file_id, f.movie_file_id,
                                                        f.track_file_id, f.episode_version_file_id,
                                                        f.movie_version_file_id) > 0
                                           OR f.unlinked_by_reset))
                       AS in_library,
                   t.added IS NOT NULL AS grabbed
            FROM tracked_downloads t
            LEFT JOIN download_files f ON f.tracked_download_id = t.id
            WHERE t.download_client_id = $1 AND t.gone_at IS NULL
            GROUP BY t.id
        ),
        -- A row rebuilt after its files' records went (its client deleted,
        -- or forgotten once gone, then listed again) knows no imports; the
        -- history still does, and its files most likely are still there.
        remembered AS (
            SELECT o.download_id
            FROM outcome o
            WHERE o.imported = 0
              AND (EXISTS (SELECT 1 FROM history h
                           WHERE h.download_id = o.download_id
                             AND h.event_type = 'downloadFolderImported')
                   OR EXISTS (SELECT 1 FROM movie_history h
                              WHERE h.download_id = o.download_id
                                AND h.event_type = 'downloadFolderImported')
                   OR EXISTS (SELECT 1 FROM music_history h
                              WHERE h.download_id = o.download_id
                                AND h.event_type = 'trackFileImported'))
        )
        SELECT o.download_id AS "download_id!", o.state AS "state!: TrackedState",
               o.has_item AS "has_item!",
               o.imported + (r.download_id IS NOT NULL)::int AS "imported!",
               o.in_library + (r.download_id IS NOT NULL)::int AS "in_library!",
               o.grabbed AS "grabbed!"
        FROM outcome o
        LEFT JOIN remembered r ON r.download_id = o.download_id
        "#,
        client_id,
    )
    .fetch_all(pool)
    .await
}

/// The output path of every download of `client_id` Denkeeper ever
/// tracked, gone ones included: a usenet client's history is capped
/// (60 jobs), so a job folder it no longer lists is still one Denkeeper
/// knows, never a stranger's leftover.
pub async fn tracked_output_paths(
    pool: &PgPool,
    client_id: i32,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT DISTINCT output_path FROM tracked_downloads
         WHERE download_client_id = $1 AND output_path <> ''",
        client_id,
    )
    .fetch_all(pool)
    .await
}

/// Every episode, movie and track file's full path, extra versions'
/// files (D186) included, for telling which downloaded files are
/// hardlinked into the library.
pub async fn library_file_paths(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT rtrim(s.path, '/') || '/' || f.relative_path AS "path!"
        FROM episode_files f JOIN series s ON s.id = f.series_id
        UNION ALL
        SELECT rtrim(m.path, '/') || '/' || f.relative_path
        FROM movie_files f JOIN movies m ON m.id = f.movie_id
        UNION ALL
        SELECT rtrim(s.path, '/') || '/' || f.relative_path
        FROM episode_version_files f JOIN series s ON s.id = f.series_id
        UNION ALL
        SELECT rtrim(m.path, '/') || '/' || f.relative_path
        FROM movie_version_files f JOIN movies m ON m.id = f.movie_id
        UNION ALL
        SELECT path FROM track_files
        "#
    )
    .fetch_all(pool)
    .await
}
