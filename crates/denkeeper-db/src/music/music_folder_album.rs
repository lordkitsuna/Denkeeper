//! Music > Library Import's albums (D198, step 23): each group of audio
//! files found in a music root folder (an album folder's, one of several
//! albums in it, or one format's copy of an album it holds twice), the
//! MusicBrainz releases offered for it, and what the user chose, kept
//! until the chosen albums are added. Looking again keeps the rows the
//! user acted on; identifying writes only rows still pending; adding
//! claims queued rows with their copies.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgPool;

/// A group of files as the review page lists it and the add reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicFolderAlbum {
    pub id: i64,
    pub root_folder_id: i32,
    /// The album folder's full path.
    pub folder: String,
    /// The album folder as shown: relative to the root folder.
    pub name: String,
    /// Tells a folder's groups apart; `''` for a folder of one.
    pub group_key: String,
    /// The group's audio files, full paths.
    pub files: Vec<String>,
    /// What the files' tags (else the folders' names) say.
    pub tag_album: Option<String>,
    pub tag_artist: Option<String>,
    pub tag_year: Option<i32>,
    /// `pending`, `proposed`, `guessed`, `local`, `error`, `confirmed`,
    /// `skipped`, `queued`, `adding`, `added` or `failed`.
    pub status: String,
    /// `tag-id`, `tags`, `folder`, `fingerprint`, `search` or `none`;
    /// `None` until identified (a pending row with `search` is the
    /// user's search, still to run).
    pub basis: Option<String>,
    /// The search made, or the id looked up.
    pub term: Option<String>,
    /// MusicBrainz's releases, closest first, as a JSON array.
    pub candidates: Value,
    /// The MusicBrainz release id the group is taken for, or `local`.
    pub chosen: Option<String>,
    pub message: Option<String>,
    /// The album it was added to.
    pub album_id: Option<i32>,
    pub updated_at: DateTime<Utc>,
}

/// A group of files the walk found, to list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFolderAlbum {
    pub folder: String,
    pub name: String,
    pub group_key: String,
    /// Never empty.
    pub files: Vec<String>,
    pub tag_album: Option<String>,
    pub tag_artist: Option<String>,
    pub tag_year: Option<i32>,
}

/// What identifying a group found.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderAlbumIdentification {
    /// `proposed`, `guessed`, `local` or `error`.
    pub status: String,
    pub basis: Option<String>,
    pub term: Option<String>,
    /// A JSON array, closest first.
    pub candidates: Value,
    /// Required by `proposed`, `guessed` and `local`.
    pub chosen: Option<String>,
    pub message: Option<String>,
}

/// A root folder's groups by how far they are, for the index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MusicFolderAlbumCounts {
    pub root_folder_id: i32,
    pub total: i64,
    pub pending: i64,
    /// Waiting for the user: guessed, local, failed lookups and adds.
    pub review: i64,
}

/// A status and how many of a root folder's groups have it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderAlbumStatusCount {
    pub status: String,
    pub count: i64,
}

/// Brings a root folder's list up to date with the groups the walk
/// found: new ones come pending; the others keep their place, those the
/// user hasn't acted on taking the files and tags found (pending again
/// when their files changed); failed lookups are tried again; groups no
/// longer found go unless queued, being added or added, or at or under
/// a folder of `unreadable` (full paths the walk couldn't read whole:
/// what was there is unknown, so nothing there is forgotten). The
/// `unreadable` folders are kept with the root folder for the page to
/// name. How many are pending now.
///
/// # Errors
/// The database's.
pub async fn sync_folder_albums(
    pool: &PgPool,
    root_folder_id: i32,
    found: &[FoundFolderAlbum],
    unreadable: &[String],
) -> Result<i64, sqlx::Error> {
    let folders: Vec<String> = found.iter().map(|album| album.folder.clone()).collect();
    let keys: Vec<String> = found.iter().map(|album| album.group_key.clone()).collect();
    let mut transaction = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM music_folder_albums
         WHERE root_folder_id = $1 AND status NOT IN ('queued', 'adding', 'added')
           AND (folder, group_key) NOT IN
               (SELECT f, k FROM unnest($2::text[], $3::text[]) AS found (f, k))
           AND NOT EXISTS (SELECT 1 FROM unnest($4::text[]) AS unreadable (u)
                           WHERE folder = u OR starts_with(folder, rtrim(u, '/') || '/'))",
        root_folder_id,
        &folders,
        &keys,
        unreadable,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!(
        "UPDATE music_root_folders SET unreadable_folders = $2
         WHERE root_folder_id = $1 AND unreadable_folders IS DISTINCT FROM $2",
        root_folder_id,
        unreadable,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!(
        "UPDATE music_folder_albums SET status = 'pending', message = NULL, updated_at = now()
         WHERE root_folder_id = $1 AND status = 'error'",
        root_folder_id,
    )
    .execute(&mut *transaction)
    .await?;
    for album in found {
        sqlx::query!(
            "INSERT INTO music_folder_albums
                 (root_folder_id, folder, name, group_key, files, tag_album, tag_artist, tag_year)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (folder, group_key) DO UPDATE
             SET name = excluded.name, files = excluded.files, tag_album = excluded.tag_album,
                 tag_artist = excluded.tag_artist, tag_year = excluded.tag_year,
                 status = CASE WHEN music_folder_albums.files = excluded.files
                               THEN music_folder_albums.status ELSE 'pending' END,
                 updated_at = now()
             WHERE music_folder_albums.status IN ('pending', 'proposed', 'guessed', 'local')
               AND (music_folder_albums.files, music_folder_albums.name,
                    music_folder_albums.tag_album, music_folder_albums.tag_artist,
                    music_folder_albums.tag_year)
                   IS DISTINCT FROM (excluded.files, excluded.name, excluded.tag_album,
                                     excluded.tag_artist, excluded.tag_year)",
            root_folder_id,
            album.folder,
            album.name,
            album.group_key,
            &album.files,
            album.tag_album,
            album.tag_artist,
            album.tag_year,
        )
        .execute(&mut *transaction)
        .await?;
    }
    let pending = sqlx::query_scalar!(
        r#"SELECT count(*) AS "pending!" FROM music_folder_albums
           WHERE root_folder_id = $1 AND status = 'pending'"#,
        root_folder_id,
    )
    .fetch_one(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(pending)
}

/// The folders under the root folder that Library Import's last walk
/// couldn't read whole, full paths; empty when it read them all.
///
/// # Errors
/// The database's.
pub async fn music_root_unreadable_folders(
    pool: &PgPool,
    root_folder_id: i32,
) -> Result<Vec<String>, sqlx::Error> {
    Ok(sqlx::query_scalar!(
        "SELECT unreadable_folders FROM music_root_folders WHERE root_folder_id = $1",
        root_folder_id,
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or_default())
}

/// The root folder's next group to identify, by name.
///
/// # Errors
/// The database's.
pub async fn next_pending_folder_album(
    pool: &PgPool,
    root_folder_id: i32,
) -> Result<Option<MusicFolderAlbum>, sqlx::Error> {
    sqlx::query_as!(
        MusicFolderAlbum,
        "SELECT id, root_folder_id, folder, name, group_key, files, tag_album, tag_artist,
                tag_year, status, basis, term, candidates, chosen, message, album_id, updated_at
         FROM music_folder_albums
         WHERE root_folder_id = $1 AND status = 'pending'
         ORDER BY lower(name), id LIMIT 1",
        root_folder_id,
    )
    .fetch_optional(pool)
    .await
}

/// Writes a pending group's identification, if its files are still
/// `files` and nothing changed it since it was read at `read_at` (its
/// `updated_at`). False when it's no longer pending (the user acted on it
/// meanwhile, or it's gone), its files changed, or it changed otherwise:
/// a search the user started while it was being identified (or while
/// MusicBrainz was busy, D218) is never overwritten by the older work.
///
/// # Errors
/// The database's.
pub async fn write_folder_album_identification(
    pool: &PgPool,
    id: i64,
    files: &[String],
    read_at: DateTime<Utc>,
    found: &FolderAlbumIdentification,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_albums
         SET status = $3, basis = $4, term = $5, candidates = $6, chosen = $7, message = $8,
             updated_at = now()
         WHERE id = $1 AND files = $2 AND status = 'pending' AND updated_at = $9",
        id,
        files,
        found.status,
        found.basis,
        found.term,
        found.candidates,
        found.chosen,
        found.message,
        read_at,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The root folder's groups with one of `statuses` (all of them when
/// empty), by name, `limit` from `offset`.
///
/// # Errors
/// The database's.
pub async fn folder_albums(
    pool: &PgPool,
    root_folder_id: i32,
    statuses: &[String],
    offset: i64,
    limit: i64,
) -> Result<Vec<MusicFolderAlbum>, sqlx::Error> {
    sqlx::query_as!(
        MusicFolderAlbum,
        "SELECT id, root_folder_id, folder, name, group_key, files, tag_album, tag_artist,
                tag_year, status, basis, term, candidates, chosen, message, album_id, updated_at
         FROM music_folder_albums
         WHERE root_folder_id = $1 AND (cardinality($2::text[]) = 0 OR status = ANY($2))
         ORDER BY lower(name), group_key, id
         OFFSET $3 LIMIT $4",
        root_folder_id,
        statuses,
        offset,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// One group.
///
/// # Errors
/// The database's.
pub async fn folder_album(pool: &PgPool, id: i64) -> Result<Option<MusicFolderAlbum>, sqlx::Error> {
    sqlx::query_as!(
        MusicFolderAlbum,
        "SELECT id, root_folder_id, folder, name, group_key, files, tag_album, tag_artist,
                tag_year, status, basis, term, candidates, chosen, message, album_id, updated_at
         FROM music_folder_albums WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await
}

/// How many of the root folder's groups have each status.
///
/// # Errors
/// The database's.
pub async fn folder_album_status_counts(
    pool: &PgPool,
    root_folder_id: i32,
) -> Result<Vec<FolderAlbumStatusCount>, sqlx::Error> {
    sqlx::query_as!(
        FolderAlbumStatusCount,
        r#"SELECT status, count(*) AS "count!" FROM music_folder_albums
           WHERE root_folder_id = $1 GROUP BY status ORDER BY status"#,
        root_folder_id,
    )
    .fetch_all(pool)
    .await
}

/// Every root folder's counts, for those with groups listed.
///
/// # Errors
/// The database's.
pub async fn folder_album_counts(
    pool: &PgPool,
) -> Result<Vec<MusicFolderAlbumCounts>, sqlx::Error> {
    sqlx::query_as!(
        MusicFolderAlbumCounts,
        r#"SELECT root_folder_id AS "root_folder_id!", count(*) AS "total!",
                  count(*) FILTER (WHERE status = 'pending') AS "pending!",
                  count(*) FILTER (WHERE status IN ('guessed', 'local', 'error', 'failed'))
                      AS "review!"
           FROM music_folder_albums GROUP BY root_folder_id ORDER BY root_folder_id"#
    )
    .fetch_all(pool)
    .await
}

/// The user's choice for a group, confirmed: a MusicBrainz release id
/// (the caller checks it's one offered) or `local`. False when the group
/// can't take it now (queued, being added, added) or is gone.
///
/// # Errors
/// The database's.
pub async fn confirm_folder_album(
    pool: &PgPool,
    id: i64,
    chosen: &str,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_albums
         SET status = 'confirmed', chosen = $2, message = NULL, updated_at = now()
         WHERE id = $1 AND status NOT IN ('queued', 'adding', 'added')",
        id,
        chosen,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Every group of the root folder with `status` (`proposed` or `local`)
/// confirmed as Denkeeper took it; how many.
///
/// # Errors
/// The database's.
pub async fn confirm_folder_albums_with_status(
    pool: &PgPool,
    root_folder_id: i32,
    status: &str,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_albums SET status = 'confirmed', message = NULL, updated_at = now()
         WHERE root_folder_id = $1 AND status = $2 AND status IN ('proposed', 'local')
           AND chosen IS NOT NULL",
        root_folder_id,
        status,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// The group left out. False when it's queued, being added, added or
/// gone.
///
/// # Errors
/// The database's.
pub async fn skip_folder_album(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_albums SET status = 'skipped', updated_at = now()
         WHERE id = $1 AND status NOT IN ('queued', 'adding', 'added')",
        id,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// A left-out group back for review: local when it was to be a local
/// album, guessed with the release it had, pending when it has none.
/// Its status now; `None` when it wasn't left out.
///
/// # Errors
/// The database's.
pub async fn include_folder_album(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE music_folder_albums
           SET status = CASE WHEN chosen IS NULL THEN 'pending'
                             WHEN chosen = 'local' THEN 'local'
                             ELSE 'guessed' END,
               updated_at = now()
           WHERE id = $1 AND status = 'skipped'
           RETURNING status AS "status!""#,
        id,
    )
    .fetch_optional(pool)
    .await
}

/// The user's search for a group: pending again with `term` (basis
/// `search`), for the next identification to run. False when the group
/// is queued, being added, added or gone.
///
/// # Errors
/// The database's.
pub async fn search_folder_album(pool: &PgPool, id: i64, term: &str) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_albums
         SET status = 'pending', basis = 'search', term = $2, message = NULL, updated_at = now()
         WHERE id = $1 AND status NOT IN ('queued', 'adding', 'added')",
        id,
        term,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The root folder's confirmed groups queued for adding; how many were.
///
/// # Errors
/// The database's.
pub async fn queue_confirmed_folder_albums(
    pool: &PgPool,
    root_folder_id: i32,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_albums SET status = 'queued', message = NULL, updated_at = now()
         WHERE root_folder_id = $1 AND status = 'confirmed'",
        root_folder_id,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Whether any group is queued or being added, on the pool or in a
/// transaction.
///
/// # Errors
/// The database's.
pub async fn any_folder_albums_to_add(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM music_folder_albums
                          WHERE status IN ('queued', 'adding')) AS "queued!""#
    )
    .fetch_one(executor)
    .await
}

/// 'adding' rows back to 'queued' (a restart's resume); how many.
///
/// # Errors
/// The database's.
pub async fn requeue_adding_folder_albums(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE music_folder_albums SET status = 'queued', updated_at = now()
         WHERE status = 'adding'"
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// In one transaction: the first queued row (by lower(name), id) and
/// every other queued row that is a copy of it, all set to 'adding' and
/// returned, the picked one first; empty when nothing is queued. A copy:
/// the same `chosen` when that isn't 'local'; for 'local', the same
/// folder and the same lower(tag_album) and lower(tag_artist) (NULLs
/// equal).
///
/// # Errors
/// The database's.
pub async fn claim_next_folder_albums(pool: &PgPool) -> Result<Vec<MusicFolderAlbum>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let Some(first) = sqlx::query!(
        r#"SELECT id, folder, chosen AS "chosen!", tag_album, tag_artist
           FROM music_folder_albums WHERE status = 'queued'
           ORDER BY lower(name), id LIMIT 1
           FOR UPDATE SKIP LOCKED"#
    )
    .fetch_optional(&mut *transaction)
    .await?
    else {
        transaction.commit().await?;
        return Ok(Vec::new());
    };
    let mut claimed = sqlx::query_as!(
        MusicFolderAlbum,
        "UPDATE music_folder_albums SET status = 'adding', updated_at = now()
         WHERE status = 'queued'
           AND (id = $1
                OR ($2::text <> 'local' AND chosen = $2::text)
                OR ($2::text = 'local' AND chosen = 'local' AND folder = $3
                    AND lower(tag_album) IS NOT DISTINCT FROM lower($4::text)
                    AND lower(tag_artist) IS NOT DISTINCT FROM lower($5::text)))
         RETURNING id, root_folder_id, folder, name, group_key, files, tag_album, tag_artist,
                   tag_year, status, basis, term, candidates, chosen, message, album_id,
                   updated_at",
        first.id,
        first.chosen,
        first.folder,
        first.tag_album,
        first.tag_artist,
    )
    .fetch_all(&mut *transaction)
    .await?;
    transaction.commit().await?;
    claimed.sort_by(|a, b| {
        (a.id != first.id)
            .cmp(&(b.id != first.id))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.id.cmp(&b.id))
    });
    Ok(claimed)
}

/// Ends a group's add: `status` is 'added' or 'failed', with what
/// happened and the album it went to.
///
/// # Errors
/// The database's; a status other than those the table takes.
pub async fn finish_folder_album(
    pool: &PgPool,
    id: i64,
    status: &str,
    message: Option<&str>,
    album_id: Option<i32>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE music_folder_albums
         SET status = $2, message = $3, album_id = $4, updated_at = now()
         WHERE id = $1",
        id,
        status,
        message,
        album_id,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Root folders with groups still to identify, the ones a start goes on
/// with.
///
/// # Errors
/// The database's.
pub async fn folder_album_roots_identifying(pool: &PgPool) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT root_folder_id AS "root_folder_id!" FROM music_folder_albums
           WHERE status = 'pending' ORDER BY 1"#
    )
    .fetch_all(pool)
    .await
}

/// Whether the command `name` with `body` is queued or running.
///
/// # Errors
/// The database's.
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

/// The library's track files under `folder` (a clean path), full paths:
/// what the walk leaves out. Only files of an album: the ones a disk
/// scan keeps as of no track are what Library Import is for (D224).
///
/// # Errors
/// The database's.
pub async fn track_file_paths_under(
    pool: &PgPool,
    folder: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let prefix = format!("{}/", folder.trim_end_matches('/'));
    sqlx::query_scalar!(
        "SELECT path FROM track_files WHERE starts_with(path, $1) AND album_id IS NOT NULL",
        prefix,
    )
    .fetch_all(pool)
    .await
}

/// Which of the MusicBrainz release groups `foreign_album_ids` the
/// library has as albums.
///
/// # Errors
/// The database's.
pub async fn albums_in_library(
    pool: &PgPool,
    foreign_album_ids: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT foreign_album_id FROM albums WHERE foreign_album_id = ANY($1)",
        foreign_album_ids,
    )
    .fetch_all(pool)
    .await
}

/// An album a group was added to, as the review page links it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedAlbumLink {
    pub id: i32,
    pub foreign_album_id: String,
    pub title: String,
}

/// The albums with ids `ids`, for links to their pages.
///
/// # Errors
/// The database's.
pub async fn added_album_links(
    pool: &PgPool,
    ids: &[i32],
) -> Result<Vec<AddedAlbumLink>, sqlx::Error> {
    sqlx::query_as!(
        AddedAlbumLink,
        "SELECT id, foreign_album_id, title FROM albums WHERE id = ANY($1)",
        ids,
    )
    .fetch_all(pool)
    .await
}
