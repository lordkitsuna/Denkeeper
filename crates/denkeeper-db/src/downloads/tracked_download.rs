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

/// `query_as!` over [`Row`]: every column of a tracked download, with its
/// episodes and albums in order and its client's name, then `$tail` (from
/// `WHERE` on) with its arguments. A macro, not a function: `query_as!`
/// checks one string literal, which `+` joins from the two.
macro_rules! select_tracked {
    ($tail:literal $(, $argument:expr)*) => {
        sqlx::query_as!(
            Row,
            r#"
            SELECT d.id, d.download_client_id, c.name AS download_client_name, d.download_id,
                   d.protocol, d.title, d.category, d.output_path, d.total_size,
                   d.remaining_size, d.remaining_ms, d.seed_ratio, d.client_status,
                   d.client_message, d.can_be_removed, d.can_move_files,
                   d.has_post_import_category, d.state AS "state: TrackedState", d.status,
                   d.status_messages, d.series_id, d.movie_id,
                   coalesce((SELECT array_agg(e.episode_id ORDER BY e.position)
                             FROM tracked_download_episodes e
                             WHERE e.tracked_download_id = d.id), '{}') AS "episode_ids!",
                   d.artist_id,
                   coalesce((SELECT array_agg(a.album_id ORDER BY a.position)
                             FROM tracked_download_albums a
                             WHERE a.tracked_download_id = d.id), '{}') AS "album_ids!",
                   d.matched_title, d.match_ambiguous, d.added, d.indexer, d.first_seen,
                   d.last_seen, d.gone_at
            FROM tracked_downloads d
            JOIN download_clients c ON c.id = d.download_client_id
            "# + $tail
            $(, $argument)*
        )
    };
}

/// The shows' queue as the searches and judges read it: downloads the
/// shows' clients still hold that aren't finished with (D8: imported,
/// failed and ignored ones leave it; a movie client's are the movies',
/// D135). One waiting for removal is finished with too: it holds nothing
/// the library wants, as an imported one, so it never stands in a
/// search's way. The queue the APIs list is [`queue_listing`].
pub async fn queue_downloads(pool: &PgPool) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = select_tracked!(
        r#"
        WHERE d.gone_at IS NULL
          AND d.state NOT IN ('imported', 'failed', 'ignored', 'awaitingRemoval')
          AND c.library = 'series'
        ORDER BY d.remaining_ms NULLS LAST, d.id
        "#
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// The shows' queue as `/api/v5/queue` lists it: [`queue_downloads`] with
/// the downloads waiting for removal, which wait for the user there.
pub async fn queue_listing(pool: &PgPool) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = select_tracked!(
        r#"
        WHERE d.gone_at IS NULL AND d.state NOT IN ('imported', 'failed', 'ignored')
          AND c.library = 'series'
        ORDER BY d.remaining_ms NULLS LAST, d.id
        "#
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// The movies' queue as the searches and judges read it: as
/// [`queue_downloads`], the movie clients' (D138).
pub async fn movie_queue_downloads(pool: &PgPool) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = select_tracked!(
        r#"
        WHERE d.gone_at IS NULL
          AND d.state NOT IN ('imported', 'failed', 'ignored', 'awaitingRemoval')
          AND c.library = 'movies'
        ORDER BY d.remaining_ms NULLS LAST, d.id
        "#
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TrackedDownload::try_from).collect()
}

/// The movies' queue as Radarr's `/api/v3/queue` lists it: as
/// [`queue_listing`], the movie clients'.
pub async fn movie_queue_listing(pool: &PgPool) -> Result<Vec<TrackedDownload>, sqlx::Error> {
    let rows = select_tracked!(
        r#"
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
    let rows = select_tracked!(
        r#"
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
    let rows = select_tracked!(
        r#"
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
    let rows = select_tracked!(
        r#"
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
    let rows = select_tracked!(
        r#"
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
    let rows = select_tracked!(
        r#"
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
    let row = select_tracked!(
        r#"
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
    let row = select_tracked!(
        r#"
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

/// The database's clock: what a poll reads before it lists its client, so
/// [`apply_poll`] can tell the rows tracked since (a grab's `added` is the
/// database's time too).
///
/// # Errors
/// A database error.
pub async fn database_now(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<DateTime<Utc>, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT now() AS "now!""#)
        .fetch_one(executor)
        .await
}

/// Writes one poll of one client in a transaction: every listed download is
/// inserted or updated, and the client's other rows are marked gone. Only
/// rows tracked before `listed_at`, when the poll began listing the
/// client ([`database_now`]), are marked gone: a grab recorded since may
/// be missing from the listing only because the client hadn't been asked
/// after it. A row's state, status and messages are written only while it
/// is in the state the poll read ([`TrackedUpdate::read_state`]). A row
/// the poll changes nothing in isn't written (so `last_seen` is when it
/// last changed or came back), which spares a new row version per item per
/// poll; a new match is written apart ([`write_match`]).
pub async fn apply_poll(
    pool: &PgPool,
    download_client_id: i32,
    protocol: &str,
    listed_at: DateTime<Utc>,
    updates: &[TrackedUpdate],
) -> Result<(), sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let mut seen = Vec::with_capacity(updates.len());
    for update in updates {
        let view = &update.view;
        let messages = messages_json(&update.status_messages);
        sqlx::query!(
            r#"
            INSERT INTO tracked_downloads (
                download_client_id, download_id, protocol, title, category, output_path,
                total_size, remaining_size, remaining_ms, seed_ratio, client_status,
                client_message, can_be_removed, can_move_files, has_post_import_category,
                client_on_hold, state, status, status_messages)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                    $18, $19)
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
                state = CASE WHEN tracked_downloads.state IS NOT DISTINCT FROM $20
                             THEN excluded.state ELSE tracked_downloads.state END,
                status = CASE WHEN tracked_downloads.state IS NOT DISTINCT FROM $20
                              THEN excluded.status ELSE tracked_downloads.status END,
                status_messages = CASE WHEN tracked_downloads.state IS NOT DISTINCT FROM $20
                                       THEN excluded.status_messages
                                       ELSE tracked_downloads.status_messages END,
                last_seen = now(), gone_at = NULL
            WHERE tracked_downloads.gone_at IS NOT NULL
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
            "#,
            // $1 to $3: the row's key and protocol.
            download_client_id,
            view.download_id,
            protocol,
            // $4 to $15: the client's view.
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
            // $16: held by the client on purpose (D192).
            update.on_hold,
            // $17 to $19: what the poll made of it.
            update.state.as_str(),
            update.status,
            messages,
            // $20: the state it was read in.
            update.read_state.map(TrackedState::as_str),
        )
        .execute(&mut *transaction)
        .await?;
        if let Some(matched) = &update.matched {
            write_match(
                &mut transaction,
                download_client_id,
                &view.download_id,
                matched,
            )
            .await?;
        }
        seen.push(view.download_id.clone());
    }
    sqlx::query!(
        r#"
        UPDATE tracked_downloads SET gone_at = now()
        WHERE download_client_id = $1 AND gone_at IS NULL AND download_id <> ALL($2)
          -- Tracked, and not grabbed again, before the client was listed.
          AND first_seen < $3 AND (added IS NULL OR added < $3)
        "#,
        download_client_id,
        &seen,
        listed_at,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

/// [`apply_poll`]'s new match for a download its upsert just wrote or
/// left as it was: the match's columns and `last_seen`, then its episode,
/// album and version links in place of the old. Only on a row without a
/// grab time: what a grab recorded (the item and episodes it named, D14)
/// is never replaced by a title match, so a grab committed after the poll
/// read the row keeps its links; the polls match only such rows anyway.
async fn write_match(
    connection: &mut sqlx::PgConnection,
    download_client_id: i32,
    download_id: &str,
    matched: &MatchUpdate,
) -> Result<(), sqlx::Error> {
    let grabbed = matched.grabbed.as_ref();
    let id = sqlx::query_scalar!(
        r#"
        UPDATE tracked_downloads SET
            series_id = $3, movie_id = $4, artist_id = $5,
            matched_title = $6, match_ambiguous = $7,
            -- Only a match read from a grab brings them; a grab's own
            -- stay.
            added = coalesce(added, $8), indexer = coalesce(indexer, $9),
            last_seen = now()
        WHERE download_client_id = $1 AND download_id = $2 AND added IS NULL
        RETURNING id
        "#,
        download_client_id,
        download_id,
        // $3 to $5: at most one of them (`tracked_downloads_one_library`).
        matched.series_id,
        matched.movie_id,
        matched.artist_id,
        // $6, $7: the title it was made from, and whether it is sure.
        matched.title,
        matched.ambiguous,
        // $8, $9: the grab's, read back from the history.
        grabbed.map(|grabbed| grabbed.added),
        grabbed.and_then(|grabbed| grabbed.indexer.as_deref()),
    )
    .fetch_optional(&mut *connection)
    .await?;
    // Grabbed since the poll read it: the grab's links stand.
    let Some(id) = id else {
        return Ok(());
    };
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
        &matched.episode_ids,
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
        SELECT $1, album, position::int4
        FROM unnest($2::int4[]) WITH ORDINALITY AS listed (album, position)
        ON CONFLICT DO NOTHING
        "#,
        id,
        &matched.album_ids,
    )
    .execute(&mut *connection)
    .await?;
    // The grab's version (D186), so its download imports into the version
    // and not the main one. A version deleted since links nothing.
    match grabbed.and_then(|grabbed| grabbed.version) {
        Some(GrabbedVersion::Series(version_id)) => {
            sqlx::query!(
                r#"
                INSERT INTO tracked_download_series_versions (tracked_download_id, version_id)
                SELECT $1, id FROM series_versions WHERE id = $2
                ON CONFLICT (tracked_download_id) DO UPDATE SET version_id = excluded.version_id
                "#,
                id,
                version_id,
            )
            .execute(&mut *connection)
            .await?;
        }
        Some(GrabbedVersion::Movie(version_id)) => {
            sqlx::query!(
                r#"
                INSERT INTO tracked_download_versions (tracked_download_id, version_id)
                SELECT $1, id FROM movie_versions WHERE id = $2
                ON CONFLICT (tracked_download_id) DO UPDATE SET version_id = excluded.version_id
                "#,
                id,
                version_id,
            )
            .execute(&mut *connection)
            .await?;
        }
        None => {}
    }
    Ok(())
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

/// The marks [`claim_imported_marks`] would claim, left unclaimed: what
/// dry run mode (D178) plans, so the download is still marked once the
/// mode is off.
///
/// # Errors
/// A database error.
pub async fn imported_marks_due(
    pool: &PgPool,
    download_client_id: i32,
) -> Result<Vec<ImportedMark>, sqlx::Error> {
    sqlx::query_as!(
        ImportedMark,
        "SELECT download_id, title FROM tracked_downloads
         WHERE download_client_id = $1 AND gone_at IS NULL AND state = 'imported'
           AND NOT client_marked_imported
         ORDER BY id",
        download_client_id
    )
    .fetch_all(pool)
    .await
}

/// An import's outcome: the state, status and the messages the queue shows
/// (upstream's `TrackedDownloadStatusMessage` list), on the download
/// `read` as the import read it. Written only while the row is still in
/// the state and gone-ness it was read in: a queue action taken while the
/// import ran (removed, blocklisted, marked failed, ignored, removed while
/// waiting for removal) stands, and the outcome is only logged. False
/// when it wasn't written.
///
/// # Errors
/// A database error.
pub async fn set_import_outcome(
    executor: impl sqlx::PgExecutor<'_>,
    read: &TrackedDownload,
    state: TrackedState,
    status: &str,
    messages: &[StatusMessage],
) -> Result<bool, sqlx::Error> {
    let messages =
        serde_json::to_value(messages).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    let written = sqlx::query!(
        r#"
        UPDATE tracked_downloads SET state = $2, status = $3, status_messages = $4
        WHERE id = $1 AND state = $5 AND gone_at IS NOT DISTINCT FROM $6
        "#,
        read.id,
        state.as_str(),
        status,
        messages,
        // $5, $6: as the import read it.
        read.state.as_str(),
        read.gone_at,
    )
    .execute(executor)
    .await?
    .rows_affected()
        > 0;
    if !written {
        outcome_not_written(read, state);
    }
    Ok(written)
}

/// Logs an import's outcome a change since its read kept out (see
/// [`set_import_outcome`]).
pub(crate) fn outcome_not_written(read: &TrackedDownload, outcome: TrackedState) {
    tracing::info!(
        download = %read.view.title,
        id = read.id,
        read_state = read.state.as_str(),
        outcome = outcome.as_str(),
        "the download changed while it was imported; the change stands, the import's outcome isn't written"
    );
}
