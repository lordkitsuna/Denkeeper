//! System > Library Reset for music (D217): every artist, album, release,
//! track and track file record cleared at once, with what hangs on them,
//! so Music > Library Import can list the albums on disk again. Records
//! only: no file is touched here. Root folders, profiles, naming, import
//! lists and their exclusions, tags, settings, indexers, download clients,
//! the downloads themselves and the reflinks' records stay.

use sqlx::{PgConnection, PgExecutor};

use crate::commands::command_names;
use crate::music::music_folder_album;

/// The queued commands a reset cancels: each names an artist or album,
/// or works on Library Import's albums (the last two, named by the
/// server's jobs), all of which go.
pub const RESET_CANCELS: &[&str] = &[
    command_names::REFRESH_ARTIST,
    command_names::REFRESH_ALBUM,
    command_names::RESCAN_FOLDERS,
    command_names::MOVE_ARTIST,
    command_names::RENAME_ARTIST,
    command_names::RETAG_FILES,
    command_names::RETAG_ARTIST,
    command_names::ALBUM_SEARCH,
    command_names::ARTIST_SEARCH,
    "IdentifyMusicFolders",
    "AddMusicFolders",
];

/// What a reset removes (or removed), counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MusicLibraryCounts {
    pub artists: i64,
    pub albums: i64,
    pub track_files: i64,
    /// Lyrics and other extra files' records.
    pub extra_files: i64,
    /// Metadata files' records (the music metadata consumers' files).
    pub metadata_files: i64,
    pub history: i64,
    pub blocklist: i64,
    pub pending_releases: i64,
    /// Music > Library Import's album groups.
    pub folder_albums: i64,
    /// The copies Library Import left, listed on Activity > Cleanup.
    pub leftovers: i64,
    /// Tracked downloads linked to an artist or an album: they stay,
    /// without the link.
    pub linked_downloads: i64,
}

/// What a reset would remove now.
///
/// # Errors
/// The database's.
pub async fn music_library_counts(
    executor: impl PgExecutor<'_>,
) -> Result<MusicLibraryCounts, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT
             (SELECT count(*) FROM artists) AS "artists!",
             (SELECT count(*) FROM albums) AS "albums!",
             (SELECT count(*) FROM track_files) AS "track_files!",
             (SELECT count(*) FROM music_extra_files WHERE kind <> 'metadata') AS "extra_files!",
             (SELECT count(*) FROM music_extra_files WHERE kind = 'metadata')
               AS "metadata_files!",
             (SELECT count(*) FROM music_history) AS "history!",
             (SELECT count(*) FROM music_blocklist) AS "blocklist!",
             (SELECT count(*) FROM music_pending_releases) AS "pending_releases!",
             (SELECT count(*) FROM music_folder_albums) AS "folder_albums!",
             (SELECT count(*) FROM music_library_leftovers) AS "leftovers!",
             (SELECT count(*) FROM tracked_downloads d
              WHERE d.artist_id IS NOT NULL
                 OR EXISTS (SELECT 1 FROM tracked_download_albums l
                            WHERE l.tracked_download_id = d.id)) AS "linked_downloads!""#
    )
    .fetch_one(executor)
    .await?;
    Ok(MusicLibraryCounts {
        artists: row.artists,
        albums: row.albums,
        track_files: row.track_files,
        extra_files: row.extra_files,
        metadata_files: row.metadata_files,
        history: row.history,
        blocklist: row.blocklist,
        pending_releases: row.pending_releases,
        folder_albums: row.folder_albums,
        leftovers: row.leftovers,
        linked_downloads: row.linked_downloads,
    })
}

/// Why [`reset_music_library`] did nothing.
#[derive(Debug, thiserror::Error)]
pub enum MusicResetError {
    #[error("Music > Library Import is adding albums; wait until it has finished, then reset")]
    LibraryImportAdding,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Clears the music library's records in the caller's transaction, the
/// tables written locked until it ends (reads go on): Library Import's
/// albums and leftovers, track files with their extra and metadata
/// files' records, history, blocklist, held releases, artists, albums
/// (their releases and tracks with them), the artists' metadata, the
/// downloads' links to artists and albums (their files' links to track
/// files marked as unlinked by the reset), and the queued commands
/// [`RESET_CANCELS`] names (with `RenameFiles` and `ManualImport` naming
/// an artist). Refused while Library Import is adding albums. What was
/// removed, counted as [`music_library_counts`] counts it.
///
/// # Errors
/// [`MusicResetError::LibraryImportAdding`]; the database's.
pub async fn reset_music_library(
    connection: &mut PgConnection,
) -> Result<MusicLibraryCounts, MusicResetError> {
    // Writers wait (an artist added through the API, a download linked
    // by the poll) so the deletes see one library; readers don't.
    sqlx::query!(
        "LOCK TABLE artists, artist_metadata, albums, album_releases, tracks, track_files,
                    music_extra_files, music_folder_albums, music_library_leftovers,
                    tracked_downloads, tracked_download_albums
         IN EXCLUSIVE MODE"
    )
    .execute(&mut *connection)
    .await?;
    if music_folder_album::any_folder_albums_to_add(&mut *connection).await? {
        return Err(MusicResetError::LibraryImportAdding);
    }
    let counts = music_library_counts(&mut *connection).await?;
    sqlx::query!("DELETE FROM music_folder_albums")
        .execute(&mut *connection)
        .await?;
    sqlx::query!("DELETE FROM music_library_leftovers")
        .execute(&mut *connection)
        .await?;
    sqlx::query!("DELETE FROM music_extra_files")
        .execute(&mut *connection)
        .await?;
    sqlx::query!("DELETE FROM music_history")
        .execute(&mut *connection)
        .await?;
    sqlx::query!("DELETE FROM music_blocklist")
        .execute(&mut *connection)
        .await?;
    sqlx::query!("DELETE FROM music_pending_releases")
        .execute(&mut *connection)
        .await?;
    // The downloads stay, unlinked; their files' records lose their
    // track files by the foreign key's SET NULL.
    sqlx::query!("DELETE FROM tracked_download_albums")
        .execute(&mut *connection)
        .await?;
    sqlx::query!("UPDATE tracked_downloads SET artist_id = NULL WHERE artist_id IS NOT NULL")
        .execute(&mut *connection)
        .await?;
    // The downloads' files the library has lose their link with the
    // track files (SET NULL) but most likely stay in the library: marked,
    // so Activity > Cleanup doesn't offer them as removed from it.
    sqlx::query!(
        "UPDATE download_files SET unlinked_by_reset = true WHERE track_file_id IS NOT NULL"
    )
    .execute(&mut *connection)
    .await?;
    // Tracks point at track files (SET NULL); releases and tracks go
    // with their albums (CASCADE); artist tags with their artists.
    sqlx::query!("DELETE FROM track_files")
        .execute(&mut *connection)
        .await?;
    sqlx::query!("DELETE FROM artists")
        .execute(&mut *connection)
        .await?;
    sqlx::query!("DELETE FROM albums")
        .execute(&mut *connection)
        .await?;
    sqlx::query!("DELETE FROM artist_metadata")
        .execute(&mut *connection)
        .await?;
    let cancels: Vec<String> = RESET_CANCELS
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    sqlx::query!(
        "UPDATE commands SET status = 'cancelled', ended_at = now()
         WHERE status = 'queued'
           AND (name = ANY($1)
                OR (name = 'RenameFiles' AND body ? 'artistId')
                OR (name = 'ManualImport' AND jsonb_path_exists(body, '$.files[*].artistId')))",
        &cancels,
    )
    .execute(&mut *connection)
    .await?;
    Ok(counts)
}
