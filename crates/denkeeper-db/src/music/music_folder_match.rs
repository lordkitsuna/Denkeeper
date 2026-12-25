//! Music > Library Import's folders (D196, 22h): a music root folder's
//! folders no artist has, the artists MusicBrainz offers for each, and
//! what the user chose, kept until the chosen artists are added.
//! Identifying writes only folders still pending, so a choice the user
//! made meanwhile stands; the user's changes leave folders being added
//! alone.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgPool;

/// A folder as the review page lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicFolderMatch {
    pub id: i64,
    pub root_folder_id: i32,
    /// The folder's name under the root folder.
    pub name: String,
    pub path: String,
    /// `pending`, `proposed`, `guessed`, `unmatched`, `error`,
    /// `confirmed`, `skipped`, `queued`, `adding`, `added` or `failed`.
    pub status: String,
    /// `tag-id`, `tags`, `folder` or `search`; `None` until identified.
    pub basis: Option<String>,
    /// The name searched for, or the id looked up.
    pub term: Option<String>,
    /// MusicBrainz's artists, best first, as a JSON array.
    pub candidates: Value,
    /// The MusicBrainz id of the artist the folder is taken for.
    pub chosen: Option<String>,
    pub message: Option<String>,
    /// The artist added from it.
    pub artist_id: Option<i32>,
    pub updated_at: DateTime<Utc>,
}

/// A root folder's folders by how far they are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MusicFolderCounts {
    pub root_folder_id: i32,
    pub total: i64,
    pub pending: i64,
    /// Waiting for the user: guessed, unmatched, failed lookups and adds.
    pub review: i64,
}

/// A folder on disk no artist has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFolder {
    /// Its name under the root folder.
    pub name: String,
    pub path: String,
}

/// A folder waiting to be identified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingFolder {
    pub id: i64,
    pub name: String,
    pub path: String,
}

/// What identifying a folder, or the user's search, found.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderIdentification {
    /// `proposed`, `guessed`, `unmatched` or `error`.
    pub status: String,
    pub basis: Option<String>,
    pub term: Option<String>,
    /// A JSON array, best first.
    pub candidates: Value,
    /// Required by `proposed` and `guessed`.
    pub chosen: Option<String>,
    pub message: Option<String>,
}

/// A queued folder claimed for adding.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedFolder {
    pub id: i64,
    pub root_folder_id: i32,
    pub name: String,
    pub path: String,
    /// The MusicBrainz id to add.
    pub chosen: String,
    pub candidates: Value,
}

/// Brings a root folder's list up to date with the folders on disk no
/// artist has (`found`): new ones come pending, those no longer among
/// them go (unless queued or being added), and those whose
/// identification failed are tried again. The user's choices stay. How
/// many are pending now.
pub async fn sync_music_folders(
    pool: &PgPool,
    root_folder_id: i32,
    found: &[FoundFolder],
) -> Result<i64, sqlx::Error> {
    let names: Vec<String> = found.iter().map(|folder| folder.name.clone()).collect();
    let paths: Vec<String> = found.iter().map(|folder| folder.path.clone()).collect();
    let mut transaction = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM music_folder_matches
         WHERE root_folder_id = $1 AND NOT (path = ANY($2::text[]))
           AND status NOT IN ('queued', 'adding')",
        root_folder_id,
        &paths,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!(
        "UPDATE music_folder_matches SET status = 'pending', message = NULL, updated_at = now()
         WHERE root_folder_id = $1 AND status = 'error'",
        root_folder_id,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!(
        "INSERT INTO music_folder_matches (root_folder_id, name, path)
         SELECT $1, name, path FROM unnest($2::text[], $3::text[]) AS f (name, path)
         ON CONFLICT (path) DO NOTHING",
        root_folder_id,
        &names,
        &paths,
    )
    .execute(&mut *transaction)
    .await?;
    let pending = sqlx::query_scalar!(
        r#"SELECT count(*) AS "pending!" FROM music_folder_matches
           WHERE root_folder_id = $1 AND status = 'pending'"#,
        root_folder_id,
    )
    .fetch_one(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(pending)
}

/// The root folder's next folder to identify, by name.
pub async fn next_pending_folder(
    pool: &PgPool,
    root_folder_id: i32,
) -> Result<Option<PendingFolder>, sqlx::Error> {
    sqlx::query_as!(
        PendingFolder,
        "SELECT id, name, path FROM music_folder_matches
         WHERE root_folder_id = $1 AND status = 'pending'
         ORDER BY lower(name), id LIMIT 1",
        root_folder_id,
    )
    .fetch_optional(pool)
    .await
}

/// Writes a pending folder's identification. False when it's no longer
/// pending (the user left it out or searched meanwhile, or it's gone).
pub async fn write_folder_identification(
    pool: &PgPool,
    id: i64,
    found: &FolderIdentification,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_matches
         SET status = $2, basis = $3, term = $4, candidates = $5, chosen = $6, message = $7,
             updated_at = now()
         WHERE id = $1 AND status = 'pending'",
        id,
        found.status,
        found.basis,
        found.term,
        found.candidates,
        found.chosen,
        found.message,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The user's search for a folder: its candidates replaced. False when
/// the folder is queued, being added or added.
pub async fn replace_folder_candidates(
    pool: &PgPool,
    id: i64,
    found: &FolderIdentification,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_matches
         SET status = $2, basis = $3, term = $4, candidates = $5, chosen = $6, message = $7,
             updated_at = now()
         WHERE id = $1 AND status NOT IN ('queued', 'adding', 'added')",
        id,
        found.status,
        found.basis,
        found.term,
        found.candidates,
        found.chosen,
        found.message,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The root folder's folders, by name.
pub async fn music_folder_matches(
    pool: &PgPool,
    root_folder_id: i32,
) -> Result<Vec<MusicFolderMatch>, sqlx::Error> {
    sqlx::query_as!(
        MusicFolderMatch,
        "SELECT id, root_folder_id, name, path, status, basis, term, candidates, chosen,
                message, artist_id, updated_at
         FROM music_folder_matches WHERE root_folder_id = $1
         ORDER BY lower(name), id",
        root_folder_id,
    )
    .fetch_all(pool)
    .await
}

pub async fn music_folder_match(
    pool: &PgPool,
    id: i64,
) -> Result<Option<MusicFolderMatch>, sqlx::Error> {
    sqlx::query_as!(
        MusicFolderMatch,
        "SELECT id, root_folder_id, name, path, status, basis, term, candidates, chosen,
                message, artist_id, updated_at
         FROM music_folder_matches WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Every root folder's counts, for those with folders listed.
pub async fn music_folder_counts(pool: &PgPool) -> Result<Vec<MusicFolderCounts>, sqlx::Error> {
    sqlx::query_as!(
        MusicFolderCounts,
        r#"SELECT root_folder_id AS "root_folder_id!", count(*) AS "total!",
                  count(*) FILTER (WHERE status = 'pending') AS "pending!",
                  count(*) FILTER (WHERE status IN ('guessed', 'unmatched', 'error', 'failed'))
                      AS "review!"
           FROM music_folder_matches GROUP BY root_folder_id ORDER BY root_folder_id"#
    )
    .fetch_all(pool)
    .await
}

/// The user's artist for a folder, confirmed. False when the folder
/// can't take it now (not identified yet, queued, being added, added).
pub async fn confirm_music_folder(
    pool: &PgPool,
    id: i64,
    chosen: &str,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_matches
         SET status = 'confirmed', chosen = $2, message = NULL, updated_at = now()
         WHERE id = $1
           AND status IN ('proposed', 'guessed', 'unmatched', 'confirmed', 'skipped', 'failed')",
        id,
        chosen,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Every proposed folder of the root folder confirmed, as Denkeeper took
/// it; how many.
pub async fn confirm_proposed_music_folders(
    pool: &PgPool,
    root_folder_id: i32,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_matches SET status = 'confirmed', updated_at = now()
         WHERE root_folder_id = $1 AND status = 'proposed'",
        root_folder_id,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// The folder left out. False when it's queued, being added or added.
pub async fn skip_music_folder(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_matches SET status = 'skipped', updated_at = now()
         WHERE id = $1 AND status NOT IN ('queued', 'adding', 'added')",
        id,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// A left-out folder back for review: guessed with the artist it had,
/// unmatched without one, pending when it was never identified. Its
/// status now, `None` when it wasn't left out.
pub async fn include_music_folder(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE music_folder_matches
         SET status = CASE WHEN chosen IS NOT NULL THEN 'guessed'
                           WHEN basis IS NULL THEN 'pending'
                           ELSE 'unmatched' END,
             updated_at = now()
         WHERE id = $1 AND status = 'skipped'
         RETURNING status AS "status!""#,
        id,
    )
    .fetch_optional(pool)
    .await
}

/// The root folder's confirmed folders queued for adding; how many were.
pub async fn queue_confirmed_music_folders(
    pool: &PgPool,
    root_folder_id: i32,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_matches SET status = 'queued', message = NULL, updated_at = now()
         WHERE root_folder_id = $1 AND status = 'confirmed'",
        root_folder_id,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Whether any folder is queued or being added.
pub async fn music_folders_queued(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM music_folder_matches
                          WHERE status IN ('queued', 'adding')) AS "queued!""#
    )
    .fetch_one(pool)
    .await
}

/// Folders left being added by a job that stopped, queued again; how
/// many.
pub async fn requeue_adding_music_folders(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_matches SET status = 'queued', updated_at = now()
         WHERE status = 'adding'"
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// The next queued folder, by name, now being added.
pub async fn claim_queued_music_folder(pool: &PgPool) -> Result<Option<QueuedFolder>, sqlx::Error> {
    sqlx::query_as!(
        QueuedFolder,
        r#"UPDATE music_folder_matches SET status = 'adding', updated_at = now()
           WHERE id = (SELECT id FROM music_folder_matches WHERE status = 'queued'
                       ORDER BY lower(name), id LIMIT 1
                       FOR UPDATE SKIP LOCKED)
           RETURNING id, root_folder_id, name, path, chosen AS "chosen!", candidates"#
    )
    .fetch_optional(pool)
    .await
}

/// Ends a folder's add: added as `artist_id`, or failed (`None`), with
/// what happened.
pub async fn finish_music_folder_add(
    pool: &PgPool,
    id: i64,
    artist_id: Option<i32>,
    message: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE music_folder_matches
         SET status = CASE WHEN $2::integer IS NULL THEN 'failed' ELSE 'added' END,
             artist_id = $2, message = $3, updated_at = now()
         WHERE id = $1",
        id,
        artist_id,
        message,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Root folders with folders still to identify, the ones a start goes on
/// with.
pub async fn music_roots_identifying(pool: &PgPool) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT root_folder_id AS "root_folder_id!" FROM music_folder_matches
           WHERE status = 'pending' ORDER BY 1"#
    )
    .fetch_all(pool)
    .await
}

/// Whether the command `name` with `body` is queued or running.
pub async fn music_folder_job_active(
    pool: &PgPool,
    name: &str,
    body: &Value,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM commands
                          WHERE name = $1 AND body = $2 AND status IN ('queued', 'started'))
           AS "active!""#,
        name,
        body,
    )
    .fetch_one(pool)
    .await
}
