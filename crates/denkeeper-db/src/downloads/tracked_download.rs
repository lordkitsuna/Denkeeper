//! Tracked downloads: what each client holds for Denkeeper and what
//! Denkeeper makes of it (D8, D22).

use chrono::DateTime;
use chrono::Utc;
use denkeeper_profiles::DownloadProtocol;
use denkeeper_profiles::Library;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;

use crate::downloads::TrackedState;

/// A tracked download with the episodes it matched, in release order.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackedDownload {
    pub id: i32,
    pub download_client_id: i32,
    pub download_client_name: String,
    pub protocol: DownloadProtocol,
    pub view: ClientView,
    pub state: TrackedState,
    /// API v5's `TrackedDownloadStatus`.
    pub status: String,
    pub status_messages: Vec<StatusMessage>,
    pub series_id: Option<i32>,
    pub episode_ids: Vec<i32>,
    /// A movie client's download: the movie (D138).
    pub movie_id: Option<i32>,
    /// A music client's download: the artist and its albums, in order
    /// (D177).
    pub artist_id: Option<i32>,
    pub album_ids: Vec<i32>,
    /// The title the match was made from; `None` before the first match.
    pub matched_title: Option<String>,
    pub match_ambiguous: bool,
    pub added: Option<DateTime<Utc>>,
    pub indexer: Option<String>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub gone_at: Option<DateTime<Utc>>,
}

/// The client's view of a download, replaced on every poll.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientView {
    pub download_id: String,
    pub title: String,
    pub category: Option<String>,
    pub output_path: String,
    /// Bytes.
    pub total_size: i64,
    pub remaining_size: i64,
    pub remaining_ms: Option<i64>,
    pub seed_ratio: Option<f64>,
    /// API v5's `QueueStatus` spelling of the client's status.
    pub client_status: String,
    pub client_message: Option<String>,
    pub can_be_removed: bool,
    pub can_move_files: bool,
    pub has_post_import_category: bool,
}

/// Upstream's `TrackedDownloadStatusMessage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusMessage {
    pub title: String,
    pub messages: Vec<String>,
}

/// One download as a poll found it, with the state worked out for it.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackedUpdate {
    pub view: ClientView,
    pub state: TrackedState,
    pub status: String,
    pub status_messages: Vec<StatusMessage>,
    /// A new match replacing the stored one; `None` keeps it.
    pub matched: Option<MatchUpdate>,
    /// The client holds it on purpose (`DownloadClientItem::on_hold`): the
    /// stalled check skips it, and letting it go restarts the clock
    /// (D192).
    pub on_hold: bool,
    /// The row's state when the poll read it; `None` for a download not
    /// tracked then. The poll's state, status and messages are written
    /// only while the row is still in it: a user's action (ignore, fail, a
    /// manual import) or a grab committed since, outside the poll's lock,
    /// stands, and the next poll reads it.
    pub read_state: Option<TrackedState>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchUpdate {
    /// The title it was made from.
    pub title: String,
    pub series_id: Option<i32>,
    pub episode_ids: Vec<i32>,
    /// A movie client's match (D138); never with a series.
    pub movie_id: Option<i32>,
    /// A music client's match: the artist and its albums (D177); never
    /// with a series or a movie.
    pub artist_id: Option<i32>,
    pub album_ids: Vec<i32>,
    pub ambiguous: bool,
    /// The match was read back from the download's grab in the history,
    /// for a row without a grab time (its client deleted and added again
    /// took the grab's row with it): the row takes what the grab wrote,
    /// as upstream's `TrackDownload` takes the grab's history.
    pub grabbed: Option<GrabbedFrom>,
}

/// What a grab wrote on its tracked download, read back from the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrabbedFrom {
    /// The grab's time: the row's `added`, so it counts as grabbed.
    pub added: DateTime<Utc>,
    pub indexer: Option<String>,
    /// The extra version grabbed for (D186); `None` for the main one.
    pub version: Option<GrabbedVersion>,
}

/// The extra version (D186) a grab was for, by library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrabbedVersion {
    Series(i32),
    Movie(i32),
}

impl MatchUpdate {
    /// Whether `row` already holds this match, so writing it again would
    /// change nothing (the poll then leaves its link rows alone). A match
    /// read from a grab always writes: it brings the grab's time.
    #[must_use]
    pub fn same_as(&self, row: &TrackedDownload) -> bool {
        self.grabbed.is_none()
            && row.matched_title.as_deref() == Some(self.title.as_str())
            && row.series_id == self.series_id
            && row.episode_ids == self.episode_ids
            && row.movie_id == self.movie_id
            && row.artist_id == self.artist_id
            && row.album_ids == self.album_ids
            && row.match_ambiguous == self.ambiguous
    }
}

struct Row {
    id: i32,
    download_client_id: i32,
    download_client_name: String,
    download_id: String,
    protocol: String,
    title: String,
    category: Option<String>,
    output_path: String,
    total_size: i64,
    remaining_size: i64,
    remaining_ms: Option<i64>,
    seed_ratio: Option<f64>,
    client_status: String,
    client_message: Option<String>,
    can_be_removed: bool,
    can_move_files: bool,
    has_post_import_category: bool,
    state: TrackedState,
    status: String,
    status_messages: Value,
    series_id: Option<i32>,
    episode_ids: Vec<i32>,
    movie_id: Option<i32>,
    artist_id: Option<i32>,
    album_ids: Vec<i32>,
    matched_title: Option<String>,
    match_ambiguous: bool,
    added: Option<DateTime<Utc>>,
    indexer: Option<String>,
    first_seen: DateTime<Utc>,
    last_seen: DateTime<Utc>,
    gone_at: Option<DateTime<Utc>>,
}

impl TryFrom<Row> for TrackedDownload {
    type Error = sqlx::Error;

    /// Fails only on a protocol the column's CHECK keeps out.
    fn try_from(row: Row) -> Result<Self, Self::Error> {
        let protocol = row
            .protocol
            .parse::<DownloadProtocol>()
            .map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
        Ok(Self {
            id: row.id,
            download_client_id: row.download_client_id,
            download_client_name: row.download_client_name,
            protocol,
            view: ClientView {
                download_id: row.download_id,
                title: row.title,
                category: row.category,
                output_path: row.output_path,
                total_size: row.total_size,
                remaining_size: row.remaining_size,
                remaining_ms: row.remaining_ms,
                seed_ratio: row.seed_ratio,
                client_status: row.client_status,
                client_message: row.client_message,
                can_be_removed: row.can_be_removed,
                can_move_files: row.can_move_files,
                has_post_import_category: row.has_post_import_category,
            },
            state: row.state,
            status: row.status,
            // The column's CHECK keeps it an array; a malformed entry would
            // be a bug, and shows as no messages rather than failing reads.
            status_messages: serde_json::from_value(row.status_messages).unwrap_or_default(),
            series_id: row.series_id,
            episode_ids: row.episode_ids,
            movie_id: row.movie_id,
            artist_id: row.artist_id,
            album_ids: row.album_ids,
            matched_title: row.matched_title,
            match_ambiguous: row.match_ambiguous,
            added: row.added,
            indexer: row.indexer,
            first_seen: row.first_seen,
            last_seen: row.last_seen,
            gone_at: row.gone_at,
        })
    }
}

/// The shows' queue: downloads the shows' clients still hold that aren't
/// finished with (D8: imported, failed and ignored ones leave it; a movie
/// client's are the movies', D135).
pub async fn queue_downloads(pool: &PgPool) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
               d.protocol, d.title, d.category, d.output_path, d.total_size, d.remaining_size,
               d.remaining_ms, d.seed_ratio, d.client_status, d.client_message, d.can_be_removed,
               d.can_move_files, d.has_post_import_category, d.state AS "state: TrackedState", d.status,
               d.status_messages, d.series_id, d.movie_id,
               coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                         FROM tracked_download_episodes e
                         WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
               d.artist_id,
               coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                         FROM tracked_download_albums a
                         WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
               d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen, d.last_seen,
               d.gone_at
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        WHERE d.gone_at IS NULL AND d.state NOT IN ('imported', 'failed', 'ignored')
          AND c.library = 'series'
        ORDER BY d.remaining_ms NULLS LAST, d.id
        "#
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// The movies' queue: as [`queue_downloads`], the movie clients' (D138).
pub async fn movie_queue_downloads(pool: &PgPool) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
               d.protocol, d.title, d.category, d.output_path, d.total_size, d.remaining_size,
               d.remaining_ms, d.seed_ratio, d.client_status, d.client_message, d.can_be_removed,
               d.can_move_files, d.has_post_import_category, d.state AS "state: TrackedState", d.status,
               d.status_messages, d.series_id, d.movie_id,
               coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                         FROM tracked_download_episodes e
                         WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
               d.artist_id,
               coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                         FROM tracked_download_albums a
                         WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
               d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen, d.last_seen,
               d.gone_at
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        WHERE d.gone_at IS NULL AND d.state NOT IN ('imported', 'failed', 'ignored')
          AND c.library = 'movies'
        ORDER BY d.remaining_ms NULLS LAST, d.id
        "#
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// The music's queue: as [`queue_downloads`], the music clients' (D177).
pub async fn music_queue_downloads(pool: &PgPool) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
               d.protocol, d.title, d.category, d.output_path, d.total_size, d.remaining_size,
               d.remaining_ms, d.seed_ratio, d.client_status, d.client_message, d.can_be_removed,
               d.can_move_files, d.has_post_import_category, d.state AS "state: TrackedState", d.status,
               d.status_messages, d.series_id, d.movie_id,
               coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                         FROM tracked_download_episodes e
                         WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
               d.artist_id,
               coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                         FROM tracked_download_albums a
                         WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
               d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen, d.last_seen,
               d.gone_at
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        WHERE d.gone_at IS NULL AND d.state NOT IN ('imported', 'failed', 'ignored')
          AND c.library = 'music'
        ORDER BY d.remaining_ms NULLS LAST, d.id
        "#
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// Every row of one client, gone ones included (a download can come back).
pub async fn tracked_downloads_of_client(
    pool: &PgPool,
    download_client_id: i32,
) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
               d.protocol, d.title, d.category, d.output_path, d.total_size, d.remaining_size,
               d.remaining_ms, d.seed_ratio, d.client_status, d.client_message, d.can_be_removed,
               d.can_move_files, d.has_post_import_category, d.state AS "state: TrackedState", d.status,
               d.status_messages, d.series_id, d.movie_id,
               coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                         FROM tracked_download_episodes e
                         WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
               d.artist_id,
               coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                         FROM tracked_download_albums a
                         WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
               d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen, d.last_seen,
               d.gone_at
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        WHERE d.download_client_id = $1
        ORDER BY d.id
        "#,
        download_client_id
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// What a poll of one client compares its items with: the client's rows
/// not gone, and gone ones whose download is among `present` (it came
/// back). Gone rows long past aren't read every minute (D181).
pub async fn tracked_downloads_for_poll(
    pool: &PgPool,
    download_client_id: i32,
    present: &[String],
) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
               d.protocol, d.title, d.category, d.output_path, d.total_size, d.remaining_size,
               d.remaining_ms, d.seed_ratio, d.client_status, d.client_message, d.can_be_removed,
               d.can_move_files, d.has_post_import_category, d.state AS "state: TrackedState", d.status,
               d.status_messages, d.series_id, d.movie_id,
               coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                         FROM tracked_download_episodes e
                         WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
               d.artist_id,
               coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                         FROM tracked_download_albums a
                         WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
               d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen, d.last_seen,
               d.gone_at
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        WHERE d.download_client_id = $1
          AND (d.gone_at IS NULL OR d.download_id = ANY($2))
        ORDER BY d.id
        "#,
        download_client_id,
        present
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// One client's downloads still in it in `state` (`importPending`,
/// `failedPending`, `importBlocked`, `imported`): what each step after a
/// poll works on, without the rest (D181).
pub async fn tracked_downloads_in_state(
    pool: &PgPool,
    download_client_id: i32,
    state: TrackedState,
) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
               d.protocol, d.title, d.category, d.output_path, d.total_size, d.remaining_size,
               d.remaining_ms, d.seed_ratio, d.client_status, d.client_message, d.can_be_removed,
               d.can_move_files, d.has_post_import_category, d.state AS "state: TrackedState", d.status,
               d.status_messages, d.series_id, d.movie_id,
               coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                         FROM tracked_download_episodes e
                         WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
               d.artist_id,
               coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                         FROM tracked_download_albums a
                         WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
               d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen, d.last_seen,
               d.gone_at
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        WHERE d.download_client_id = $1 AND d.gone_at IS NULL AND d.state = $2
        ORDER BY d.id
        "#,
        download_client_id,
        state.as_str()
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// One client's blocked downloads not announced yet: what the manual
/// interaction notices read each poll, without the ones told of before
/// (D181).
pub async fn blocked_downloads_to_announce(
    pool: &PgPool,
    download_client_id: i32,
) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
               d.protocol, d.title, d.category, d.output_path, d.total_size, d.remaining_size,
               d.remaining_ms, d.seed_ratio, d.client_status, d.client_message, d.can_be_removed,
               d.can_move_files, d.has_post_import_category, d.state AS "state: TrackedState", d.status,
               d.status_messages, d.series_id, d.movie_id,
               coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                         FROM tracked_download_episodes e
                         WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
               d.artist_id,
               coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                         FROM tracked_download_albums a
                         WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
               d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen, d.last_seen,
               d.gone_at
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        WHERE d.download_client_id = $1 AND d.gone_at IS NULL AND d.state = 'importBlocked'
          AND NOT d.manual_interaction_notified
        ORDER BY d.id
        "#,
        download_client_id
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// Forgets downloads gone from their client since before `before` (their
/// files' and matches' rows go with them). A download that comes back
/// after that is tracked anew, as upstream, which forgets at once (D181).
pub async fn delete_gone_tracked_downloads(
    pool: &PgPool,
    before: DateTime<Utc>,
) -> Result<u64, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM tracked_downloads WHERE gone_at < $1", before)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

pub async fn tracked_download(
    pool: &PgPool,
    id: i32,
) -> Result<Option<TrackedDownload>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
               d.protocol, d.title, d.category, d.output_path, d.total_size, d.remaining_size,
               d.remaining_ms, d.seed_ratio, d.client_status, d.client_message, d.can_be_removed,
               d.can_move_files, d.has_post_import_category, d.state AS "state: TrackedState", d.status,
               d.status_messages, d.series_id, d.movie_id,
               coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                         FROM tracked_download_episodes e
                         WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
               d.artist_id,
               coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                         FROM tracked_download_albums a
                         WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
               d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen, d.last_seen,
               d.gone_at
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        WHERE d.id = $1
        "#,
        id
    )
    .fetch_optional(pool)
    .await?;
    row.map(TrackedDownload::try_from).transpose()
}

/// The download one of `library`'s clients knows by `download_id`
/// (upstream's `TrackedDownloadService.Find`): one still listed first,
/// else the one seen last.
pub async fn tracked_download_by_download_id(
    pool: &PgPool,
    library: Library,
    download_id: &str,
) -> Result<Option<TrackedDownload>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
               d.protocol, d.title, d.category, d.output_path, d.total_size, d.remaining_size,
               d.remaining_ms, d.seed_ratio, d.client_status, d.client_message, d.can_be_removed,
               d.can_move_files, d.has_post_import_category, d.state AS "state: TrackedState", d.status,
               d.status_messages, d.series_id, d.movie_id,
               coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                         FROM tracked_download_episodes e
                         WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
               d.artist_id,
               coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                         FROM tracked_download_albums a
                         WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
               d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen, d.last_seen,
               d.gone_at
        FROM tracked_downloads d
        JOIN download_clients c ON c.id = d.download_client_id
        WHERE d.download_id = $1 AND c.library = $2
        ORDER BY d.gone_at IS NOT NULL, d.last_seen DESC
        LIMIT 1
        "#,
        download_id,
        super::download_client::column(library)
    )
    .fetch_optional(pool)
    .await?;
    row.map(TrackedDownload::try_from).transpose()
}

/// Writes one poll of one client in a transaction: every listed download is
/// inserted or updated, and the client's other rows are marked gone. A
/// row's state, status and messages are written only while it is in the
/// state the poll read ([`TrackedUpdate::read_state`]). A row
/// the poll changes nothing in isn't written (so `last_seen` is when it
/// last changed or came back), which spares a new row version per item per
/// poll.
pub async fn apply_poll(
    pool: &PgPool,
    download_client_id: i32,
    protocol: &str,
    updates: &[TrackedUpdate],
) -> Result<(), sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let mut seen = Vec::with_capacity(updates.len());
    for update in updates {
        let view = &update.view;
        let messages = messages_json(&update.status_messages);
        let matched = update.matched.as_ref();
        let grabbed = matched.and_then(|matched| matched.grabbed.as_ref());
        let id = sqlx::query_scalar!(
            r#"
            INSERT INTO tracked_downloads (
                download_client_id, download_id, protocol, title, category, output_path,
                total_size, remaining_size, remaining_ms, seed_ratio, client_status,
                client_message, can_be_removed, can_move_files, has_post_import_category,
                state, status, status_messages, series_id, matched_title, match_ambiguous,
                movie_id, artist_id, client_on_hold, added, indexer)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                    $18, $20, $21, coalesce($22, false), $23, $24, $25, $26, $27)
            ON CONFLICT (download_client_id, download_id) DO UPDATE SET
                title = excluded.title, category = excluded.category,
                output_path = excluded.output_path, total_size = excluded.total_size,
                remaining_size = excluded.remaining_size, remaining_ms = excluded.remaining_ms,
                seed_ratio = excluded.seed_ratio, client_status = excluded.client_status,
                client_message = excluded.client_message,
                can_be_removed = excluded.can_be_removed,
                can_move_files = excluded.can_move_files,
                has_post_import_category = excluded.has_post_import_category,
                client_on_hold = excluded.client_on_hold,
                -- Only from the state the poll read: what changed it
                -- since stands.
                state = CASE WHEN tracked_downloads.state IS NOT DISTINCT FROM $28
                             THEN excluded.state ELSE tracked_downloads.state END,
                status = CASE WHEN tracked_downloads.state IS NOT DISTINCT FROM $28
                              THEN excluded.status ELSE tracked_downloads.status END,
                status_messages = CASE WHEN tracked_downloads.state IS NOT DISTINCT FROM $28
                                       THEN excluded.status_messages
                                       ELSE tracked_downloads.status_messages END,
                series_id = CASE WHEN $19 THEN excluded.series_id
                                 ELSE tracked_downloads.series_id END,
                movie_id = CASE WHEN $19 THEN excluded.movie_id
                                ELSE tracked_downloads.movie_id END,
                artist_id = CASE WHEN $19 THEN excluded.artist_id
                                 ELSE tracked_downloads.artist_id END,
                matched_title = CASE WHEN $19 THEN excluded.matched_title
                                     ELSE tracked_downloads.matched_title END,
                match_ambiguous = CASE WHEN $19 THEN excluded.match_ambiguous
                                       ELSE tracked_downloads.match_ambiguous END,
                -- Only a match read from a grab brings them; a grab's own
                -- stay.
                added = coalesce(tracked_downloads.added, excluded.added),
                indexer = coalesce(tracked_downloads.indexer, excluded.indexer),
                last_seen = now(), gone_at = NULL
            WHERE $19
               OR tracked_downloads.gone_at IS NOT NULL
               OR (tracked_downloads.title, tracked_downloads.category,
                   tracked_downloads.output_path, tracked_downloads.total_size,
                   tracked_downloads.remaining_size, tracked_downloads.remaining_ms,
                   tracked_downloads.seed_ratio, tracked_downloads.client_status,
                   tracked_downloads.client_message, tracked_downloads.can_be_removed,
                   tracked_downloads.can_move_files,
                   tracked_downloads.has_post_import_category, tracked_downloads.state,
                   tracked_downloads.status, tracked_downloads.status_messages,
                   tracked_downloads.client_on_hold)
                  IS DISTINCT FROM
                  (excluded.title, excluded.category, excluded.output_path,
                   excluded.total_size, excluded.remaining_size, excluded.remaining_ms,
                   excluded.seed_ratio, excluded.client_status, excluded.client_message,
                   excluded.can_be_removed, excluded.can_move_files,
                   excluded.has_post_import_category, excluded.state, excluded.status,
                   excluded.status_messages, excluded.client_on_hold)
            RETURNING id
            "#,
            download_client_id,
            view.download_id,
            protocol,
            view.title,
            view.category,
            view.output_path,
            view.total_size,
            view.remaining_size,
            view.remaining_ms,
            view.seed_ratio,
            view.client_status,
            view.client_message,
            view.can_be_removed,
            view.can_move_files,
            view.has_post_import_category,
            update.state.as_str(),
            update.status,
            messages,
            matched.is_some(),
            matched.and_then(|matched| matched.series_id),
            matched.map(|matched| matched.title.as_str()),
            matched.map(|matched| matched.ambiguous),
            matched.and_then(|matched| matched.movie_id),
            matched.and_then(|matched| matched.artist_id),
            update.on_hold,
            grabbed.map(|grabbed| grabbed.added),
            grabbed.and_then(|grabbed| grabbed.indexer.as_deref()),
            update.read_state.map(TrackedState::as_str),
        )
        .fetch_optional(&mut *transaction)
        .await?;
        // A new match always writes its row, so `id` is there with one.
        if let (Some(matched), Some(id)) = (matched, id) {
            sqlx::query!(
                "DELETE FROM tracked_download_episodes WHERE tracked_download_id = $1",
                id
            )
            .execute(&mut *transaction)
            .await?;
            sqlx::query!(
                r#"
                INSERT INTO tracked_download_episodes (tracked_download_id, episode_id, position)
                SELECT $1, episode, position::int4
                FROM unnest($2::int4[]) WITH ORDINALITY AS listed (episode, position)
                ON CONFLICT DO NOTHING
                "#,
                id,
                &matched.episode_ids,
            )
            .execute(&mut *transaction)
            .await?;
            sqlx::query!(
                "DELETE FROM tracked_download_albums WHERE tracked_download_id = $1",
                id
            )
            .execute(&mut *transaction)
            .await?;
            sqlx::query!(
                r#"
                INSERT INTO tracked_download_albums (tracked_download_id, album_id, position)
                SELECT $1, album, position::int4
                FROM unnest($2::int4[]) WITH ORDINALITY AS listed (album, position)
                ON CONFLICT DO NOTHING
                "#,
                id,
                &matched.album_ids,
            )
            .execute(&mut *transaction)
            .await?;
            // The grab's version (D186), so its download imports into
            // the version and not the main one. A version deleted since
            // links nothing.
            match grabbed.and_then(|grabbed| grabbed.version) {
                Some(GrabbedVersion::Series(version_id)) => {
                    sqlx::query!(
                        r#"
                        INSERT INTO tracked_download_series_versions
                            (tracked_download_id, version_id)
                        SELECT $1, id FROM series_versions WHERE id = $2
                        ON CONFLICT (tracked_download_id)
                            DO UPDATE SET version_id = excluded.version_id
                        "#,
                        id,
                        version_id,
                    )
                    .execute(&mut *transaction)
                    .await?;
                }
                Some(GrabbedVersion::Movie(version_id)) => {
                    sqlx::query!(
                        r#"
                        INSERT INTO tracked_download_versions
                            (tracked_download_id, version_id)
                        SELECT $1, id FROM movie_versions WHERE id = $2
                        ON CONFLICT (tracked_download_id)
                            DO UPDATE SET version_id = excluded.version_id
                        "#,
                        id,
                        version_id,
                    )
                    .execute(&mut *transaction)
                    .await?;
                }
                None => {}
            }
        }
        seen.push(view.download_id.clone());
    }
    sqlx::query!(
        r#"
        UPDATE tracked_downloads SET gone_at = now()
        WHERE download_client_id = $1 AND gone_at IS NULL AND download_id <> ALL($2)
        "#,
        download_client_id,
        &seen,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

fn messages_json(messages: &[StatusMessage]) -> Value {
    let mut list = Vec::with_capacity(messages.len());
    for message in messages {
        list.push(serde_json::json!({ "title": message.title, "messages": message.messages }));
    }
    Value::Array(list)
}

/// Sets a tracked download's state (`ignored` from the queue, later the
/// import's outcomes); `false` if there is no such row.
pub async fn set_tracked_state(
    executor: impl sqlx::PgExecutor<'_>,
    id: i32,
    state: TrackedState,
) -> Result<bool, sqlx::Error> {
    let updated = sqlx::query!(
        "UPDATE tracked_downloads SET state = $2 WHERE id = $1",
        id,
        state.as_str()
    )
    .execute(executor)
    .await?;
    Ok(updated.rows_affected() > 0)
}

/// Marks a tracked download gone now, as when the client drops it; the next
/// poll brings it back if the client still lists it.
pub async fn stop_tracking(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    let updated = sqlx::query!(
        "UPDATE tracked_downloads SET gone_at = now() WHERE id = $1 AND gone_at IS NULL",
        id
    )
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() > 0)
}

/// What a grab records about the download it sent (D14): the release, the
/// indexer, and the episodes it holds, matched or declared by the user.
#[derive(Debug, Clone, PartialEq)]
pub struct Grab {
    pub download_client_id: i32,
    pub download_id: String,
    pub protocol: DownloadProtocol,
    pub title: String,
    pub indexer: String,
    pub series_id: i32,
    pub episode_ids: Vec<i32>,
    pub ambiguous: bool,
}

/// Records a grab in the caller's transaction. A row the monitor already
/// made for the same download takes the grab's match. Any row of the same
/// download, gone or still in the client (its duplicate of a release it
/// holds), starts over as this grab, as upstream, whose
/// `TrackedDownloadAlreadyImported` reads the latest history event and
/// finds the grab: downloading, no messages, not marked imported in the
/// client nor announced as blocked, its stall clock restarted (D192), and
/// no file outcomes (D8), so files an earlier grab imported are imported
/// again rather than counting as done while the library lacks them. The
/// earlier grab's history stays. Returns the row id.
pub async fn record_grab(
    connection: &mut sqlx::PgConnection,
    grab: &Grab,
) -> Result<i32, sqlx::Error> {
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title, output_path,
                                       total_size, remaining_size, client_status, series_id,
                                       matched_title, match_ambiguous, added, indexer)
        VALUES ($1, $2, $3, $4, '', 0, 0, 'queued', $5, $4, $6, now(), $7)
        ON CONFLICT (download_client_id, download_id) DO UPDATE SET
            series_id = excluded.series_id, matched_title = excluded.matched_title,
            match_ambiguous = excluded.match_ambiguous, added = excluded.added,
            indexer = excluded.indexer,
            state = 'downloading', status = 'ok', status_messages = '[]'::jsonb,
            client_marked_imported = false, manual_interaction_notified = false,
            progress_at = now(), gone_at = NULL
        RETURNING id
        "#,
        grab.download_client_id,
        grab.download_id,
        grab.protocol.as_str(),
        grab.title,
        grab.series_id,
        grab.ambiguous,
        grab.indexer,
    )
    .fetch_one(&mut *connection)
    .await?;
    start_over(connection, id).await?;
    sqlx::query!(
        "DELETE FROM tracked_download_episodes WHERE tracked_download_id = $1",
        id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        INSERT INTO tracked_download_episodes (tracked_download_id, episode_id, position)
        SELECT $1, episode, position::int4
        FROM unnest($2::int4[]) WITH ORDINALITY AS listed (episode, position)
        ON CONFLICT DO NOTHING
        "#,
        id,
        &grab.episode_ids,
    )
    .execute(&mut *connection)
    .await?;
    Ok(id)
}

/// Clears what an earlier grab's import made of the download's files
/// (D8): a grab starts the row over (see [`record_grab`]), and the grab's
/// upsert resets the rest of it.
async fn start_over(connection: &mut sqlx::PgConnection, id: i32) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM download_files WHERE tracked_download_id = $1",
        id
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// A movie grab (D135): the movie a download on a movie client is for.
#[derive(Debug, Clone)]
pub struct MovieGrab {
    pub download_client_id: i32,
    pub download_id: String,
    pub protocol: DownloadProtocol,
    pub title: String,
    pub indexer: String,
    pub movie_id: i32,
}

/// [`record_grab`] for a movie: the row takes the movie, and no series or
/// episodes; a row of the same download starts over as that does. Returns
/// the row id.
pub async fn record_movie_grab(
    connection: &mut sqlx::PgConnection,
    grab: &MovieGrab,
) -> Result<i32, sqlx::Error> {
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title, output_path,
                                       total_size, remaining_size, client_status, movie_id,
                                       matched_title, match_ambiguous, added, indexer)
        VALUES ($1, $2, $3, $4, '', 0, 0, 'queued', $5, $4, false, now(), $6)
        ON CONFLICT (download_client_id, download_id) DO UPDATE SET
            movie_id = excluded.movie_id, series_id = NULL,
            matched_title = excluded.matched_title, match_ambiguous = false,
            added = excluded.added, indexer = excluded.indexer,
            state = 'downloading', status = 'ok', status_messages = '[]'::jsonb,
            client_marked_imported = false, manual_interaction_notified = false,
            progress_at = now(), gone_at = NULL
        RETURNING id
        "#,
        grab.download_client_id,
        grab.download_id,
        grab.protocol.as_str(),
        grab.title,
        grab.movie_id,
        grab.indexer,
    )
    .fetch_one(&mut *connection)
    .await?;
    start_over(connection, id).await?;
    sqlx::query!(
        "DELETE FROM tracked_download_episodes WHERE tracked_download_id = $1",
        id
    )
    .execute(&mut *connection)
    .await?;
    Ok(id)
}

/// What a music grab records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicGrab {
    pub download_client_id: i32,
    pub download_id: String,
    pub protocol: DownloadProtocol,
    pub title: String,
    pub indexer: String,
    pub artist_id: i32,
    /// In the release's order.
    pub album_ids: Vec<i32>,
}

/// [`record_grab`] for music: the row takes the artist and its albums,
/// and no series, episodes or movie; a row of the same download starts
/// over as that does. Returns the row id.
pub async fn record_music_grab(
    connection: &mut sqlx::PgConnection,
    grab: &MusicGrab,
) -> Result<i32, sqlx::Error> {
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title, output_path,
                                       total_size, remaining_size, client_status, artist_id,
                                       matched_title, match_ambiguous, added, indexer)
        VALUES ($1, $2, $3, $4, '', 0, 0, 'queued', $5, $4, false, now(), $6)
        ON CONFLICT (download_client_id, download_id) DO UPDATE SET
            artist_id = excluded.artist_id, series_id = NULL, movie_id = NULL,
            matched_title = excluded.matched_title, match_ambiguous = false,
            added = excluded.added, indexer = excluded.indexer,
            state = 'downloading', status = 'ok', status_messages = '[]'::jsonb,
            client_marked_imported = false, manual_interaction_notified = false,
            progress_at = now(), gone_at = NULL
        RETURNING id
        "#,
        grab.download_client_id,
        grab.download_id,
        grab.protocol.as_str(),
        grab.title,
        grab.artist_id,
        grab.indexer,
    )
    .fetch_one(&mut *connection)
    .await?;
    start_over(connection, id).await?;
    sqlx::query!(
        "DELETE FROM tracked_download_episodes WHERE tracked_download_id = $1",
        id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "DELETE FROM tracked_download_albums WHERE tracked_download_id = $1",
        id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        INSERT INTO tracked_download_albums (tracked_download_id, album_id, position)
        SELECT $1, album, position::integer
        FROM unnest($2::int4[]) WITH ORDINALITY AS a (album, position)
        "#,
        id,
        &grab.album_ids,
    )
    .execute(&mut *connection)
    .await?;
    Ok(id)
}

/// Marks the download's manual-interaction notice as sent. False when it
/// already was: upstream announces a blocked download once.
///
/// # Errors
/// A database error.
pub async fn claim_manual_interaction_notice(
    executor: impl sqlx::PgExecutor<'_>,
    id: i32,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE tracked_downloads SET manual_interaction_notified = true
         WHERE id = $1 AND NOT manual_interaction_notified",
        id
    )
    .execute(executor)
    .await?
    .rows_affected()
        == 1)
}

/// A download to mark imported in its client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedMark {
    pub download_id: String,
    pub title: String,
}

/// One client's imported downloads, still in it, not marked imported in it
/// yet, now recorded as marked: upstream marks a download (its post-import
/// category) once, when its import completes, whichever import that was.
/// Recorded before the client is asked, so a failure isn't retried every
/// poll, as upstream's event isn't.
///
/// # Errors
/// A database error.
pub async fn claim_imported_marks(
    pool: &PgPool,
    download_client_id: i32,
) -> Result<Vec<ImportedMark>, sqlx::Error> {
    sqlx::query_as!(
        ImportedMark,
        "UPDATE tracked_downloads SET client_marked_imported = true
         WHERE download_client_id = $1 AND gone_at IS NULL AND state = 'imported'
           AND NOT client_marked_imported
         RETURNING download_id, title",
        download_client_id
    )
    .fetch_all(pool)
    .await
}

/// An import's outcome: the state, status and the messages the queue shows
/// (upstream's `TrackedDownloadStatusMessage` list).
pub async fn set_import_outcome(
    executor: impl sqlx::PgExecutor<'_>,
    id: i32,
    state: TrackedState,
    status: &str,
    messages: &[StatusMessage],
) -> Result<(), sqlx::Error> {
    let messages =
        serde_json::to_value(messages).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    sqlx::query!(
        "UPDATE tracked_downloads SET state = $2, status = $3, status_messages = $4 WHERE id = $1",
        id,
        state.as_str(),
        status,
        messages,
    )
    .execute(executor)
    .await?;
    Ok(())
}
