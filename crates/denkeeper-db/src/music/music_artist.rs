//! Artists, their metadata, albums, releases and tracks (D177), as
//! Lidarr keeps them: metadata is its own row, shared by the library's
//! artist and every track crediting it; albums and tracks point at
//! metadata. A refresh writes through these in one transaction.

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgConnection, PgExecutor, PgPool};

/// What local artists', albums', releases' and tracks' ids (D198) start
/// with; the schema ties `artist_metadata.local` and `albums.local` to it.
pub const LOCAL_ID_PREFIX: &str = "local-";

/// Whether a stored MusicBrainz id field holds a local id (D198): an
/// artist, album, release or track made from files' tags, not
/// MusicBrainz's.
#[must_use]
pub fn is_local_id(foreign_id: &str) -> bool {
    foreign_id.starts_with(LOCAL_ID_PREFIX)
}

/// What MusicBrainz says of an artist (Lidarr's `ArtistMetadata`).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistMetadataInput {
    pub foreign_artist_id: String,
    pub name: String,
    pub sort_name: String,
    pub disambiguation: String,
    pub artist_type: Option<String>,
    /// `continuing` or `ended`.
    pub status: String,
    pub aliases: Vec<String>,
    pub genres: Vec<String>,
    /// API v1's `Links`: `[{url, name}]`.
    pub links: serde_json::Value,
    pub rating: Option<f32>,
    pub rating_votes: i32,
}

/// An artist to add: its metadata and the user's choices.
#[derive(Debug, Clone, PartialEq)]
pub struct NewArtist {
    pub metadata: ArtistMetadataInput,
    pub clean_name: String,
    pub sort_name: String,
    pub path: String,
    pub monitored: bool,
    /// `all`, `none` or `new`.
    pub monitor_new_items: String,
    pub quality_profile_id: i32,
    pub metadata_profile_id: i32,
    pub tags: Vec<i32>,
    /// Lidarr's `AddArtistOptions`, kept until the first search.
    pub add_options: Option<serde_json::Value>,
}

/// What a refresh needs of a library artist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistForRefresh {
    pub id: i32,
    pub artist_metadata_id: i32,
    pub foreign_artist_id: String,
    pub name: String,
    pub monitor_new_items: String,
    pub metadata_profile_id: i32,
    /// A local artist (D198): made from its files' tags, never looked up
    /// on MusicBrainz.
    pub local: bool,
}

/// An album as stored, as a refresh compares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAlbum {
    pub id: i32,
    pub foreign_album_id: String,
    pub monitored: bool,
    pub release_date: Option<NaiveDate>,
}

/// An album (a release group) from MusicBrainz with its releases.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumInput {
    pub foreign_album_id: String,
    pub title: String,
    pub clean_title: String,
    pub disambiguation: String,
    pub release_date: Option<NaiveDate>,
    pub album_type: String,
    pub secondary_types: Vec<String>,
    pub releases: Vec<ReleaseInput>,
    /// API v1's `MediaCover`s, `[{coverType, remoteUrl}]`.
    pub images: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseInput {
    pub foreign_release_id: String,
    pub title: String,
    pub status: String,
    /// Milliseconds.
    pub duration: i64,
    pub labels: Vec<String>,
    pub countries: Vec<String>,
    pub disambiguation: String,
    pub release_date: Option<NaiveDate>,
    /// API v1's `MediumResource`s: `[{mediumNumber, mediumName, mediumFormat}]`.
    pub media: serde_json::Value,
    /// MusicBrainz's choice for a new release (the most tracks); a stored
    /// release keeps its own.
    pub monitored: bool,
    pub tracks: Vec<TrackInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInput {
    pub foreign_track_id: String,
    pub foreign_recording_id: String,
    pub artist_metadata_id: i32,
    pub track_number: String,
    pub absolute_track_number: i32,
    pub title: String,
    /// Milliseconds.
    pub duration: i64,
    pub medium_number: i32,
}

/// Sets an artist's metadata status: `deleted` when MusicBrainz no
/// longer has it (Lidarr's `ArtistNotFoundException`); the next refresh
/// that finds it sets MusicBrainz's again.
pub async fn set_artist_metadata_status(
    pool: &PgPool,
    artist_metadata_id: i32,
    status: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE artist_metadata SET status = $2 WHERE id = $1",
        artist_metadata_id,
        status
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Adds or updates the metadata row for `metadata.foreign_artist_id`.
pub async fn upsert_artist_metadata(
    connection: &mut PgConnection,
    metadata: &ArtistMetadataInput,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO artist_metadata (foreign_artist_id, name, sort_name, disambiguation,
            artist_type, status, aliases, genres, links, rating, rating_votes)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        ON CONFLICT (foreign_artist_id) DO UPDATE SET
            name = EXCLUDED.name, sort_name = EXCLUDED.sort_name,
            disambiguation = EXCLUDED.disambiguation, artist_type = EXCLUDED.artist_type,
            status = EXCLUDED.status, aliases = EXCLUDED.aliases, genres = EXCLUDED.genres,
            links = EXCLUDED.links, rating = EXCLUDED.rating,
            rating_votes = EXCLUDED.rating_votes
        RETURNING id
        "#,
        metadata.foreign_artist_id,
        metadata.name,
        metadata.sort_name,
        metadata.disambiguation,
        metadata.artist_type,
        metadata.status,
        &metadata.aliases,
        &metadata.genres,
        metadata.links,
        metadata.rating,
        metadata.rating_votes,
    )
    .fetch_one(connection)
    .await
}

/// A track artist's metadata: added when unknown, left alone otherwise
/// (a credit tells less than the artist's own refresh).
pub async fn note_credited_artist(
    connection: &mut PgConnection,
    metadata: &ArtistMetadataInput,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        WITH added AS (
            INSERT INTO artist_metadata (foreign_artist_id, name, sort_name, disambiguation)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (foreign_artist_id) DO NOTHING
            RETURNING id
        )
        SELECT id AS "id!" FROM added
        UNION ALL
        SELECT id FROM artist_metadata WHERE foreign_artist_id = $1
        LIMIT 1
        "#,
        metadata.foreign_artist_id,
        metadata.name,
        metadata.sort_name,
        metadata.disambiguation,
    )
    .fetch_one(connection)
    .await
}

/// The artist's metadata row brought up to date. When MusicBrainz
/// answered with another id (it merged the artist into another), the
/// row takes the new id; a metadata row already holding it (a track
/// artist's) gives its albums and tracks to this one and goes. When
/// that row is another library artist's, the delete fails: two library
/// artists MusicBrainz merged are for the user to resolve.
pub async fn update_artist_metadata(
    connection: &mut PgConnection,
    metadata_id: i32,
    metadata: &ArtistMetadataInput,
) -> Result<(), sqlx::Error> {
    let other = sqlx::query_scalar!(
        "SELECT id FROM artist_metadata WHERE foreign_artist_id = $1 AND id <> $2",
        metadata.foreign_artist_id,
        metadata_id
    )
    .fetch_optional(&mut *connection)
    .await?;
    if let Some(other) = other {
        sqlx::query!(
            "UPDATE albums SET artist_metadata_id = $1 WHERE artist_metadata_id = $2",
            metadata_id,
            other
        )
        .execute(&mut *connection)
        .await?;
        sqlx::query!(
            "UPDATE tracks SET artist_metadata_id = $1 WHERE artist_metadata_id = $2",
            metadata_id,
            other
        )
        .execute(&mut *connection)
        .await?;
        sqlx::query!("DELETE FROM artist_metadata WHERE id = $1", other)
            .execute(&mut *connection)
            .await?;
    }
    sqlx::query!(
        r#"
        UPDATE artist_metadata SET foreign_artist_id = $2, name = $3, sort_name = $4,
            disambiguation = $5, artist_type = $6, status = $7, aliases = $8, genres = $9,
            links = $10, rating = $11, rating_votes = $12
        WHERE id = $1
        "#,
        metadata_id,
        metadata.foreign_artist_id,
        metadata.name,
        metadata.sort_name,
        metadata.disambiguation,
        metadata.artist_type,
        metadata.status,
        &metadata.aliases,
        &metadata.genres,
        metadata.links,
        metadata.rating,
        metadata.rating_votes,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Adds an artist with its metadata and tags; its albums come with the
/// first refresh.
///
/// # Errors
/// A path or metadata already in the library breaks a unique rule.
pub async fn add_artist(pool: &PgPool, artist: &NewArtist) -> Result<i32, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let id = insert_artist(&mut transaction, artist).await?;
    transaction.commit().await?;
    Ok(id)
}

/// [`add_artist`] inside the caller's transaction, so what goes with the
/// add (its refresh) is written with it.
///
/// # Errors
/// As [`add_artist`].
pub async fn insert_artist(
    connection: &mut PgConnection,
    artist: &NewArtist,
) -> Result<i32, sqlx::Error> {
    let metadata_id = upsert_artist_metadata(&mut *connection, &artist.metadata).await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO artists (artist_metadata_id, clean_name, sort_name, path, monitored,
            monitor_new_items, quality_profile_id, metadata_profile_id, add_options)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id
        "#,
        metadata_id,
        artist.clean_name,
        artist.sort_name,
        artist.path,
        artist.monitored,
        artist.monitor_new_items,
        artist.quality_profile_id,
        artist.metadata_profile_id,
        artist.add_options,
    )
    .fetch_one(&mut *connection)
    .await?;
    sqlx::query!(
        "INSERT INTO artist_tags (artist_id, tag_id) SELECT $1, tag FROM unnest($2::int4[]) AS tag
         ON CONFLICT DO NOTHING",
        id,
        &artist.tags
    )
    .execute(connection)
    .await?;
    Ok(id)
}

/// A library artist as a refresh reads it; `None` when there's none.
pub async fn artist_for_refresh(
    pool: &PgPool,
    artist_id: i32,
) -> Result<Option<ArtistForRefresh>, sqlx::Error> {
    sqlx::query_as!(
        ArtistForRefresh,
        r#"
        SELECT a.id, a.artist_metadata_id, m.foreign_artist_id, m.name, a.monitor_new_items,
               a.metadata_profile_id, m.local
        FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
        WHERE a.id = $1
        "#,
        artist_id
    )
    .fetch_optional(pool)
    .await
}

/// The albums credited to an artist's metadata.
pub async fn stored_albums(
    connection: &mut PgConnection,
    artist_metadata_id: i32,
) -> Result<Vec<StoredAlbum>, sqlx::Error> {
    sqlx::query_as!(
        StoredAlbum,
        "SELECT id, foreign_album_id, monitored, release_date FROM albums
         WHERE artist_metadata_id = $1 ORDER BY id",
        artist_metadata_id
    )
    .fetch_all(connection)
    .await
}

/// Of an artist's stored albums not in `listed`, the MusicBrainz ids of
/// those a refresh keeps (Lidarr's `RefreshAlbumService.ShouldDelete`
/// false): added by hand or with track files. Local albums (D198) aren't
/// among them: they aren't MusicBrainz's to look up.
pub async fn kept_albums(
    pool: &PgPool,
    artist_metadata_id: i32,
    listed: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT al.foreign_album_id FROM albums al
        WHERE al.artist_metadata_id = $1 AND NOT (al.foreign_album_id = ANY($2))
          AND NOT al.local
          AND (al.add_type = 'manual'
               OR EXISTS (SELECT 1 FROM track_files tf WHERE tf.album_id = al.id))
        ORDER BY al.id
        "#,
        artist_metadata_id,
        listed
    )
    .fetch_all(pool)
    .await
}

/// An album as `RefreshAlbum` reads it: its ids, its artist's, and
/// whether a refresh not finding it deletes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumForRefresh {
    pub id: i32,
    pub foreign_album_id: String,
    pub artist_metadata_id: i32,
    pub foreign_artist_id: String,
    /// The library artist, if the album's is one.
    pub artist_id: Option<i32>,
    pub artist_path: Option<String>,
    /// Neither added by hand nor with track files.
    pub deletable: bool,
    /// A local album (D198): nothing of it is on MusicBrainz.
    pub local: bool,
}

/// An album as `RefreshAlbum` reads it; `None` when there's none.
pub async fn album_for_refresh(
    pool: &PgPool,
    album_id: i32,
) -> Result<Option<AlbumForRefresh>, sqlx::Error> {
    sqlx::query_as!(
        AlbumForRefresh,
        r#"
        SELECT al.id, al.foreign_album_id, al.artist_metadata_id, m.foreign_artist_id,
               a.id AS "artist_id?", a.path AS "artist_path?",
               (al.add_type = 'automatic'
                AND NOT EXISTS (SELECT 1 FROM track_files tf WHERE tf.album_id = al.id))
                   AS "deletable!",
               al.local
        FROM albums al
        JOIN artist_metadata m ON m.id = al.artist_metadata_id
        LEFT JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE al.id = $1
        "#,
        album_id
    )
    .fetch_optional(pool)
    .await
}

/// Locks an album's row for the rest of the transaction, then tells
/// whether a refresh not finding it may delete it now: still automatic,
/// not local, without track files. The lock comes first, in its own
/// statement, so the check sees every file linked to the album before
/// it (an import adding one meanwhile waits for the lock, then fails
/// its link, instead of losing it to the delete). False when there's no
/// such album.
pub async fn lock_deletable_album(
    connection: &mut PgConnection,
    album_id: i32,
) -> Result<bool, sqlx::Error> {
    if sqlx::query_scalar!("SELECT id FROM albums WHERE id = $1 FOR UPDATE", album_id)
        .fetch_optional(&mut *connection)
        .await?
        .is_none()
    {
        return Ok(false);
    }
    Ok(sqlx::query_scalar!(
        r#"
        SELECT (al.add_type = 'automatic' AND NOT al.local
                AND NOT EXISTS (SELECT 1 FROM track_files tf WHERE tf.album_id = al.id))
                   AS "deletable!"
        FROM albums al WHERE al.id = $1
        "#,
        album_id
    )
    .fetch_optional(connection)
    .await?
    .unwrap_or(false))
}

/// Deletes one album, with its releases and tracks, if it is still
/// automatic, not local and without track files (what
/// [`lock_deletable_album`] checked); whether it did.
pub async fn delete_album_row(
    executor: impl PgExecutor<'_>,
    album_id: i32,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        r#"
        DELETE FROM albums al
        WHERE al.id = $1 AND al.add_type = 'automatic' AND NOT al.local
          AND NOT EXISTS (SELECT 1 FROM track_files tf WHERE tf.album_id = al.id)
        "#,
        album_id
    )
    .execute(executor)
    .await?
    .rows_affected()
        > 0)
}

/// An artist's albums flagged to be searched once added, the flags
/// cleared (Lidarr's `AlbumRefreshedService.Search` and `SetAddOptions`).
pub async fn take_albums_to_search(
    pool: &PgPool,
    artist_metadata_id: i32,
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        UPDATE albums SET search_on_add = false
        WHERE artist_metadata_id = $1 AND search_on_add
        RETURNING id
        "#,
        artist_metadata_id
    )
    .fetch_all(pool)
    .await
}

/// The albums [`delete_albums_except`] removes, by id: read first, in
/// the same transaction, so what is said about them (Lidarr's
/// `AlbumDeletedEvent`) is read while they are there. The candidates'
/// rows are locked first, in their own statement, as
/// [`lock_deletable_album`] does: an import linking a track file to one
/// meanwhile either committed before (and the check sees its file) or
/// waits and then fails its link, never losing the file to the delete
/// (the audit's I3).
pub async fn removable_albums(
    connection: &mut PgConnection,
    artist_metadata_id: i32,
    keep: &[String],
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT al.id FROM albums al
        WHERE al.artist_metadata_id = $1 AND NOT (al.foreign_album_id = ANY($2))
          AND al.add_type = 'automatic' AND NOT al.local
        ORDER BY al.id
        FOR UPDATE
        "#,
        artist_metadata_id,
        keep
    )
    .fetch_all(&mut *connection)
    .await?;
    sqlx::query_scalar!(
        r#"
        SELECT al.id FROM albums al
        WHERE al.artist_metadata_id = $1 AND NOT (al.foreign_album_id = ANY($2))
          AND al.add_type = 'automatic' AND NOT al.local
          AND NOT EXISTS (SELECT 1 FROM track_files tf WHERE tf.album_id = al.id)
        ORDER BY al.id
        "#,
        artist_metadata_id,
        keep
    )
    .fetch_all(connection)
    .await
}

/// Removes an artist's albums MusicBrainz no longer lists for it, with
/// their releases and tracks, but for those added by hand or with track
/// files (Lidarr's `ShouldDelete`) and local ones (D198), which
/// MusicBrainz never lists.
pub async fn delete_albums_except(
    connection: &mut PgConnection,
    artist_metadata_id: i32,
    keep: &[String],
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        r#"
        DELETE FROM albums al
        WHERE al.artist_metadata_id = $1 AND NOT (al.foreign_album_id = ANY($2))
          AND al.add_type = 'automatic' AND NOT al.local
          AND NOT EXISTS (SELECT 1 FROM track_files tf WHERE tf.album_id = al.id)
        "#,
        artist_metadata_id,
        keep
    )
    .execute(connection)
    .await?
    .rows_affected())
}

/// A stored album MusicBrainz merged into a listed one (Lidarr's
/// `OldForeignAlbumIds`, which MusicBrainz itself doesn't give).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumMerge {
    /// The id it's stored under.
    pub old_foreign_album_id: String,
    /// The listed album's id it was merged into.
    pub foreign_album_id: String,
}

/// Of an artist's stored MusicBrainz albums not in `listed`, those with
/// a release MusicBrainz now lists under a listed album: a merged
/// release group's releases keep their ids under the group they were
/// merged into. `releases` and `release_albums` pair each listed release
/// with its album's id; an album with releases under several listed
/// albums goes with the first of them in that order.
pub async fn albums_merged_by_release(
    executor: impl PgExecutor<'_>,
    artist_metadata_id: i32,
    listed: &[String],
    releases: &[String],
    release_albums: &[String],
) -> Result<Vec<AlbumMerge>, sqlx::Error> {
    sqlx::query_as!(
        AlbumMerge,
        r#"
        SELECT DISTINCT ON (al.id) al.foreign_album_id AS "old_foreign_album_id!",
               moved.foreign_album AS "foreign_album_id!"
        FROM albums al
        JOIN album_releases r ON r.album_id = al.id
        JOIN unnest($3::text[], $4::text[]) WITH ORDINALITY
             AS moved (foreign_release, foreign_album, ord)
          ON moved.foreign_release = r.foreign_release_id
        WHERE al.artist_metadata_id = $1 AND NOT (al.foreign_album_id = ANY($2))
          AND NOT al.local
        ORDER BY al.id, moved.ord
        "#,
        artist_metadata_id,
        listed,
        releases,
        release_albums
    )
    .fetch_all(executor)
    .await
}

/// What [`merge_album`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergedAlbum {
    /// The album's row now stored under the new id.
    pub id: i32,
    /// The other album's row, folded into it and deleted.
    pub folded: Option<i32>,
}

/// Re-keys the artist's stored album `from` to `to`, the id MusicBrainz
/// merged its release group into (Lidarr's `MoveEntity`): the row stays,
/// with its monitoring, its releases (so the user's release choice),
/// files, history and all else pointing at it, and the refresh then
/// writes it as `to`. When an album is stored as `to` already, one is
/// folded into the other ([`fold_album`]): `from` into it, as Lidarr's
/// `MergeEntity` does, when it has releases; else it is an empty copy
/// (one an earlier refresh added beside `from`), folded into `from`,
/// which is then re-keyed. `None` when the artist has no MusicBrainz
/// album `from`: nothing changes.
pub async fn merge_album(
    connection: &mut PgConnection,
    artist_metadata_id: i32,
    from: &str,
    to: &str,
) -> Result<Option<MergedAlbum>, sqlx::Error> {
    let Some(id) = sqlx::query_scalar!(
        "SELECT id FROM albums
         WHERE foreign_album_id = $1 AND artist_metadata_id = $2 AND NOT local FOR UPDATE",
        from,
        artist_metadata_id
    )
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(None);
    };
    let stored = sqlx::query!(
        r#"
        SELECT al.id,
               EXISTS (SELECT 1 FROM album_releases r WHERE r.album_id = al.id)
                   AS "has_releases!"
        FROM albums al WHERE al.foreign_album_id = $1 AND al.id <> $2 FOR UPDATE OF al
        "#,
        to,
        id
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some(other) = stored else {
        rekey_album(connection, id, to).await?;
        return Ok(Some(MergedAlbum { id, folded: None }));
    };
    if other.has_releases {
        fold_album(connection, other.id, id).await?;
        return Ok(Some(MergedAlbum {
            id: other.id,
            folded: Some(id),
        }));
    }
    fold_album(connection, id, other.id).await?;
    rekey_album(connection, id, to).await?;
    Ok(Some(MergedAlbum {
        id,
        folded: Some(other.id),
    }))
}

async fn rekey_album(
    connection: &mut PgConnection,
    album_id: i32,
    foreign_album_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE albums SET foreign_album_id = $2 WHERE id = $1",
        album_id,
        foreign_album_id
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Folds album `gone` into album `kept` and deletes it: its releases
/// (unmonitored when `kept` has a monitored release, one per album),
/// track files, extra files, history, leftovers, Library Import rows,
/// downloads and blocklist and pending entries move to `kept`, which
/// keeps its own flags but becomes added by hand if `gone` was.
async fn fold_album(
    connection: &mut PgConnection,
    kept: i32,
    gone: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE album_releases SET monitored = false
         WHERE album_id = $1 AND monitored
           AND EXISTS (SELECT 1 FROM album_releases chosen
                       WHERE chosen.album_id = $2 AND chosen.monitored)",
        gone,
        kept
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        WITH releases AS (UPDATE album_releases SET album_id = $1 WHERE album_id = $2),
             files AS (UPDATE track_files SET album_id = $1 WHERE album_id = $2),
             extras AS (UPDATE music_extra_files SET album_id = $1 WHERE album_id = $2),
             history AS (UPDATE music_history SET album_id = $1 WHERE album_id = $2),
             leftovers AS (
                 UPDATE music_library_leftovers SET album_id = $1 WHERE album_id = $2),
             folders AS (UPDATE music_folder_albums SET album_id = $1 WHERE album_id = $2),
             downloads AS (
                 INSERT INTO tracked_download_albums (tracked_download_id, album_id, position)
                 SELECT tracked_download_id, $1, position FROM tracked_download_albums
                 WHERE album_id = $2
                 ON CONFLICT DO NOTHING),
             blocked AS (
                 UPDATE music_blocklist SET album_ids = array_replace(album_ids, $2, $1)
                 WHERE $2 = ANY(album_ids))
        UPDATE music_pending_releases SET album_ids = array_replace(album_ids, $2, $1)
        WHERE $2 = ANY(album_ids)
        "#,
        kept,
        gone
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "UPDATE albums kept SET add_type = 'manual' FROM albums gone
         WHERE kept.id = $1 AND gone.id = $2 AND gone.add_type = 'manual'",
        kept,
        gone
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!("DELETE FROM albums WHERE id = $1", gone)
        .execute(connection)
        .await?;
    Ok(())
}

/// Adds or updates an album, then its releases and their tracks.
/// `monitored_if_new` applies only to a new album; a stored one keeps
/// its flag. One release ends up monitored (Lidarr's
/// `MonitorSingleRelease`): of the monitored ones (the stored ones'
/// flags, MusicBrainz's choice for new ones; all when none is) the one
/// with most tracks, the first of equals.
///
/// Track files follow their tracks (Lidarr's
/// `RefreshAlbumService.GetLocalChildren`): a release moved here from
/// another album brings its files along. A stored release MusicBrainz
/// no longer lists for the album is left alone when it is among
/// `also_written`, the releases the caller writes under other albums in
/// the same transaction (this album's own may be among them too): that
/// album's write moves it with its files, whichever is written first.
/// Any other is deleted, its files first moved to the tracks of one
/// listed release (by recording, else by medium and position; Lidarr
/// merges through old ids, which MusicBrainz doesn't give). One whose
/// files no listed release takes whole stays, so no file loses its
/// tracks. A deleted monitored release hands its flag to the release
/// its files moved to; one that stays keeps it.
pub async fn write_album(
    connection: &mut PgConnection,
    artist_metadata_id: i32,
    album: &AlbumInput,
    monitored_if_new: bool,
    also_written: &[String],
    now: DateTime<Utc>,
) -> Result<i32, sqlx::Error> {
    let album_id = sqlx::query_scalar!(
        r#"
        INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title,
            disambiguation, release_date, album_type, secondary_types, monitored, added,
            last_info_sync, images)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10, $11)
        ON CONFLICT (foreign_album_id) DO UPDATE SET
            artist_metadata_id = EXCLUDED.artist_metadata_id, title = EXCLUDED.title,
            clean_title = EXCLUDED.clean_title, disambiguation = EXCLUDED.disambiguation,
            release_date = EXCLUDED.release_date, album_type = EXCLUDED.album_type,
            secondary_types = EXCLUDED.secondary_types, last_info_sync = EXCLUDED.last_info_sync,
            images = EXCLUDED.images
        RETURNING id
        "#,
        artist_metadata_id,
        album.foreign_album_id,
        album.title,
        album.clean_title,
        album.disambiguation,
        album.release_date,
        album.album_type,
        &album.secondary_types,
        monitored_if_new,
        now,
        album.images,
    )
    .fetch_one(&mut *connection)
    .await?;

    let stored = sqlx::query!(
        "SELECT id, foreign_release_id, monitored FROM album_releases
         WHERE album_id = $1 ORDER BY id",
        album_id
    )
    .fetch_all(&mut *connection)
    .await?;
    // Upstream's order: monitored ones first considered, most tracks wins.
    let flags: Vec<bool> = album
        .releases
        .iter()
        .map(|release| {
            stored
                .iter()
                .find(|row| row.foreign_release_id == release.foreign_release_id)
                .map_or(release.monitored, |row| row.monitored)
        })
        .collect();
    let any_monitored = flags.iter().any(|flag| *flag);
    let chosen = album
        .releases
        .iter()
        .zip(&flags)
        .enumerate()
        .filter(|(_, (_, flag))| **flag || !any_monitored)
        .fold(
            None,
            |best: Option<(usize, usize)>, (at, (release, _))| match best {
                Some((_, count)) if count >= release.tracks.len() => best,
                _ => Some((at, release.tracks.len())),
            },
        )
        .map(|(at, _)| at);
    sqlx::query!(
        "UPDATE album_releases SET monitored = false WHERE album_id = $1 AND monitored",
        album_id
    )
    .execute(&mut *connection)
    .await?;
    let mut written = Vec::with_capacity(album.releases.len());
    for release in &album.releases {
        written.push(write_release(connection, album_id, release).await?);
    }
    let mut monitored = chosen.and_then(|at| written.get(at).copied());

    let dropped: Vec<_> = stored
        .iter()
        .filter(|row| {
            !also_written.contains(&row.foreign_release_id)
                && !album
                    .releases
                    .iter()
                    .any(|release| release.foreign_release_id == row.foreign_release_id)
        })
        .collect();
    if !dropped.is_empty() {
        let dropped_ids: Vec<i32> = dropped.iter().map(|row| row.id).collect();
        let with_files: Vec<LinkedTrack> = linked_tracks(connection, &dropped_ids)
            .await?
            .into_iter()
            .filter(|track| track.track_file_id.is_some())
            .collect();
        let mut listed_tracks = if with_files.is_empty() {
            Vec::new()
        } else {
            linked_tracks(connection, &written).await?
        };
        let mut deleted = Vec::with_capacity(dropped.len());
        for row in dropped {
            let files: Vec<&LinkedTrack> = with_files
                .iter()
                .filter(|track| track.album_release_id == row.id)
                .collect();
            if !files.is_empty() {
                let Some((target, moves)) = release_file_moves(&files, &listed_tracks, &written)
                else {
                    if row.monitored {
                        monitored = Some(row.id);
                    }
                    continue;
                };
                move_track_files(connection, &moves).await?;
                for file_move in &moves {
                    if let Some(track) = listed_tracks
                        .iter_mut()
                        .find(|track| track.id == file_move.to_track)
                    {
                        track.track_file_id = Some(file_move.track_file_id);
                    }
                }
                if row.monitored {
                    monitored = Some(target);
                }
            }
            deleted.push(row.id);
        }
        sqlx::query!("DELETE FROM album_releases WHERE id = ANY($1)", &deleted)
            .execute(&mut *connection)
            .await?;
    }
    if let Some(release_id) = monitored {
        sqlx::query!(
            "UPDATE album_releases SET monitored = true WHERE id = $1",
            release_id
        )
        .execute(&mut *connection)
        .await?;
    }

    // The files of releases moved here from another album, and their
    // extra files, are this album's now.
    let moved = sqlx::query_scalar!(
        r#"
        UPDATE track_files tf SET album_id = $1
        FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
        WHERE r.album_id = $1 AND t.track_file_id = tf.id AND tf.album_id IS DISTINCT FROM $1
        RETURNING tf.id AS "id!"
        "#,
        album_id
    )
    .fetch_all(&mut *connection)
    .await?;
    if !moved.is_empty() {
        sqlx::query!(
            "UPDATE music_extra_files SET album_id = $1 WHERE track_file_id = ANY($2)",
            album_id,
            &moved
        )
        .execute(&mut *connection)
        .await?;
    }
    // So are their tracks' history and leftovers, the grab and the
    // download those came from (Lidarr's `MergeEntity` moves history
    // with releases), so the album they left takes none of it along
    // when it goes.
    sqlx::query!(
        r#"
        WITH moved AS (
            SELECT h.id, h.album_id AS from_album, h.download_id
            FROM music_history h
            JOIN tracks t ON t.id = h.track_id
            JOIN album_releases r ON r.id = t.album_release_id
            WHERE r.album_id = $1 AND h.album_id IS DISTINCT FROM $1
        ), grabs AS (
            SELECT h.id FROM music_history h
            JOIN moved m ON h.album_id = m.from_album AND h.download_id = m.download_id
            WHERE h.track_id IS NULL
        ), downloads AS (
            UPDATE tracked_download_albums tda SET album_id = $1
            FROM tracked_downloads td,
                 (SELECT download_id, min(from_album) AS from_album FROM moved
                  GROUP BY download_id) m
            WHERE td.id = tda.tracked_download_id AND td.download_id = m.download_id
              AND tda.album_id = m.from_album
              AND NOT EXISTS (SELECT 1 FROM tracked_download_albums kept
                              WHERE kept.tracked_download_id = tda.tracked_download_id
                                AND kept.album_id = $1)
        )
        UPDATE music_history SET album_id = $1
        WHERE id IN (SELECT id FROM moved UNION SELECT id FROM grabs)
        "#,
        album_id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "UPDATE music_library_leftovers l SET album_id = $1
         FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.album_id = $1 AND l.track_id = t.id AND l.album_id IS DISTINCT FROM $1",
        album_id
    )
    .execute(&mut *connection)
    .await?;
    Ok(album_id)
}

/// Adds or updates a release under `album_id`, unmonitored
/// ([`write_album`] picks the monitored one), then its tracks; its id.
/// A stored track MusicBrainz no longer lists for it is deleted, but
/// one with a file first hands it to a listed track without one, of the
/// same recording, else at the same medium and position; one whose file
/// no track takes stays, so the file keeps its track.
async fn write_release(
    connection: &mut PgConnection,
    album_id: i32,
    release: &ReleaseInput,
) -> Result<i32, sqlx::Error> {
    let track_count = i32::try_from(release.tracks.len()).unwrap_or(i32::MAX);
    let release_id = sqlx::query_scalar!(
        r#"
        INSERT INTO album_releases (album_id, foreign_release_id, title, status, duration,
            labels, countries, disambiguation, release_date, media, track_count, monitored)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, false)
        ON CONFLICT (foreign_release_id) DO UPDATE SET
            album_id = EXCLUDED.album_id, title = EXCLUDED.title, status = EXCLUDED.status,
            duration = EXCLUDED.duration, labels = EXCLUDED.labels,
            countries = EXCLUDED.countries, disambiguation = EXCLUDED.disambiguation,
            release_date = EXCLUDED.release_date, media = EXCLUDED.media,
            track_count = EXCLUDED.track_count, monitored = false
        RETURNING id
        "#,
        album_id,
        release.foreign_release_id,
        release.title,
        release.status,
        release.duration,
        &release.labels,
        &release.countries,
        release.disambiguation,
        release.release_date,
        release.media,
        track_count,
    )
    .fetch_one(&mut *connection)
    .await?;

    let tracks = &release.tracks;
    let ids: Vec<String> = tracks.iter().map(|t| t.foreign_track_id.clone()).collect();
    let recordings: Vec<String> = tracks
        .iter()
        .map(|t| t.foreign_recording_id.clone())
        .collect();
    let artists: Vec<i32> = tracks.iter().map(|t| t.artist_metadata_id).collect();
    let numbers: Vec<String> = tracks.iter().map(|t| t.track_number.clone()).collect();
    let absolute: Vec<i32> = tracks.iter().map(|t| t.absolute_track_number).collect();
    let titles: Vec<String> = tracks.iter().map(|t| t.title.clone()).collect();
    let durations: Vec<i64> = tracks.iter().map(|t| t.duration).collect();
    let media: Vec<i32> = tracks.iter().map(|t| t.medium_number).collect();
    sqlx::query!(
        r#"
        INSERT INTO tracks (album_release_id, foreign_track_id, foreign_recording_id,
            artist_metadata_id, track_number, absolute_track_number, title, duration,
            medium_number)
        SELECT $1, * FROM unnest($2::text[], $3::text[], $4::int4[], $5::text[], $6::int4[],
                                 $7::text[], $8::int8[], $9::int4[])
        ON CONFLICT (foreign_track_id) DO UPDATE SET
            album_release_id = EXCLUDED.album_release_id,
            foreign_recording_id = EXCLUDED.foreign_recording_id,
            artist_metadata_id = EXCLUDED.artist_metadata_id,
            track_number = EXCLUDED.track_number,
            absolute_track_number = EXCLUDED.absolute_track_number, title = EXCLUDED.title,
            duration = EXCLUDED.duration, medium_number = EXCLUDED.medium_number
        -- An unchanged track isn't rewritten (D264): a daily refresh would
        -- otherwise make a new row version of every track.
        WHERE (tracks.album_release_id, tracks.foreign_recording_id,
               tracks.artist_metadata_id, tracks.track_number, tracks.absolute_track_number,
               tracks.title, tracks.duration, tracks.medium_number)
          IS DISTINCT FROM
              (EXCLUDED.album_release_id, EXCLUDED.foreign_recording_id,
               EXCLUDED.artist_metadata_id, EXCLUDED.track_number, EXCLUDED.absolute_track_number,
               EXCLUDED.title, EXCLUDED.duration, EXCLUDED.medium_number)
        "#,
        release_id,
        &ids,
        &recordings,
        &artists,
        &numbers,
        &absolute,
        &titles,
        &durations,
        &media,
    )
    .execute(&mut *connection)
    .await?;

    let (mut listed, dropped): (Vec<LinkedTrack>, Vec<LinkedTrack>) =
        linked_tracks(connection, &[release_id])
            .await?
            .into_iter()
            .partition(|track| ids.contains(&track.foreign_track_id));
    if dropped.is_empty() {
        return Ok(release_id);
    }
    let mut moves = Vec::new();
    let mut deleted = Vec::with_capacity(dropped.len());
    for track in &dropped {
        if track.track_file_id.is_none() {
            deleted.push(track.id);
        } else if let Some(file_move) =
            take_file(track, &mut listed, TrackMatch::RecordingOrPosition)
        {
            moves.push(file_move);
            deleted.push(track.id);
        }
    }
    move_track_files(connection, &moves).await?;
    sqlx::query!("DELETE FROM tracks WHERE id = ANY($1)", &deleted)
        .execute(connection)
        .await?;
    Ok(release_id)
}

/// A stored track as a refresh moves files between tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LinkedTrack {
    id: i32,
    album_release_id: i32,
    foreign_track_id: String,
    foreign_recording_id: String,
    medium_number: i32,
    /// Its position on its medium.
    absolute_track_number: i32,
    track_file_id: Option<i32>,
}

/// A track file handed from a track MusicBrainz dropped to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrackFileMove {
    from_track: i32,
    to_track: i32,
    track_file_id: i32,
}

/// How a dropped track's file finds the track it moves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackMatch {
    /// One of the same MusicBrainz recording only.
    Recording,
    /// One of the same recording, else one at the same medium and position.
    RecordingOrPosition,
}

/// The tracks of the releases `release_ids`, in medium and position order.
async fn linked_tracks(
    connection: &mut PgConnection,
    release_ids: &[i32],
) -> Result<Vec<LinkedTrack>, sqlx::Error> {
    sqlx::query_as!(
        LinkedTrack,
        r#"
        SELECT id, album_release_id, foreign_track_id, foreign_recording_id, medium_number,
               absolute_track_number, track_file_id
        FROM tracks WHERE album_release_id = ANY($1)
        ORDER BY album_release_id, medium_number, absolute_track_number, id
        "#,
        release_ids
    )
    .fetch_all(connection)
    .await
}

/// Links each move's file to its new track, and points what named the
/// old track (Library Import's leftovers, the history) at the new one,
/// before the old track is deleted.
async fn move_track_files(
    connection: &mut PgConnection,
    moves: &[TrackFileMove],
) -> Result<(), sqlx::Error> {
    if moves.is_empty() {
        return Ok(());
    }
    let from: Vec<i32> = moves.iter().map(|file_move| file_move.from_track).collect();
    let to: Vec<i32> = moves.iter().map(|file_move| file_move.to_track).collect();
    let files: Vec<i32> = moves
        .iter()
        .map(|file_move| file_move.track_file_id)
        .collect();
    sqlx::query!(
        r#"
        UPDATE tracks t SET track_file_id = m.file
        FROM unnest($1::int4[], $2::int4[]) AS m(track, file)
        WHERE t.id = m.track
        "#,
        &to,
        &files
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        UPDATE music_library_leftovers l SET track_id = m.target
        FROM unnest($1::int4[], $2::int4[]) AS m(track, target)
        WHERE l.track_id = m.track
        "#,
        &from,
        &to
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        UPDATE music_history h SET track_id = m.target
        FROM unnest($1::int4[], $2::int4[]) AS m(track, target)
        WHERE h.track_id = m.track
        "#,
        &from,
        &to
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Where the files of a dropped release go (its tracks holding one,
/// `files`): into the first of `releases` (their tracks among `targets`)
/// that takes every one by recording, else the first that takes every
/// one by recording or by medium and position. The release and the
/// moves; `None` when no release takes them all.
fn release_file_moves(
    files: &[&LinkedTrack],
    targets: &[LinkedTrack],
    releases: &[i32],
) -> Option<(i32, Vec<TrackFileMove>)> {
    for by in [TrackMatch::Recording, TrackMatch::RecordingOrPosition] {
        for release in releases {
            let mut candidates: Vec<LinkedTrack> = targets
                .iter()
                .filter(|track| track.album_release_id == *release)
                .cloned()
                .collect();
            let moves: Option<Vec<TrackFileMove>> = files
                .iter()
                .map(|track| take_file(track, &mut candidates, by))
                .collect();
            if let Some(moves) = moves {
                return Some((*release, moves));
            }
        }
    }
    None
}

/// Hands `track`'s file to a track of `targets` without one (marked as
/// holding it then): one of the same recording, else, by
/// `RecordingOrPosition`, one at the same medium and position. `None`
/// when `track` has no file or no track takes it.
fn take_file(
    track: &LinkedTrack,
    targets: &mut [LinkedTrack],
    by: TrackMatch,
) -> Option<TrackFileMove> {
    let file = track.track_file_id?;
    let at = targets
        .iter()
        .position(|target| {
            target.track_file_id.is_none()
                && target.foreign_recording_id == track.foreign_recording_id
        })
        .or_else(|| match by {
            TrackMatch::Recording => None,
            TrackMatch::RecordingOrPosition => targets.iter().position(|target| {
                target.track_file_id.is_none()
                    && target.medium_number == track.medium_number
                    && target.absolute_track_number == track.absolute_track_number
            }),
        })?;
    let target = targets.get_mut(at)?;
    target.track_file_id = Some(file);
    Some(TrackFileMove {
        from_track: track.id,
        to_track: target.id,
        track_file_id: file,
    })
}

/// Marks the artist refreshed.
pub async fn finish_artist_refresh(
    connection: &mut PgConnection,
    artist_id: i32,
    now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE artists SET last_info_sync = $2 WHERE id = $1",
        artist_id,
        now
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// What the API shows of a library artist: its row, metadata, tags and
/// Lidarr's statistics (`ArtistStatisticsRepository`: over the monitored
/// release of each album, tracks counted when the album is monitored and
/// released; no track files yet).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistView {
    pub id: i32,
    pub artist_metadata_id: i32,
    pub foreign_artist_id: String,
    pub name: String,
    pub disambiguation: String,
    pub artist_type: Option<String>,
    /// `continuing` or `ended`.
    pub status: String,
    pub genres: Vec<String>,
    pub links: serde_json::Value,
    /// API v1's `MediaCover`s, `[{coverType, remoteUrl}]`.
    pub images: serde_json::Value,
    pub rating: Option<f32>,
    pub rating_votes: i32,
    pub clean_name: String,
    /// The search name (`normalize_artist_title`: `beatles`), what Lidarr's
    /// API calls `sortName` and lists sort by.
    pub sort_name: String,
    /// MusicBrainz's sort name (`Beatles, The`), what `{Artist SortName}`
    /// names folders by (D192).
    pub metadata_sort_name: String,
    pub path: String,
    pub monitored: bool,
    pub monitor_new_items: String,
    pub quality_profile_id: i32,
    pub metadata_profile_id: i32,
    pub added: DateTime<Utc>,
    pub last_info_sync: Option<DateTime<Utc>>,
    pub add_options: Option<serde_json::Value>,
    pub tags: Vec<i32>,
    /// Albums with a monitored release holding tracks.
    pub album_count: i64,
    pub track_count: i64,
    pub total_track_count: i64,
    pub track_file_count: i64,
    /// Bytes of the track files of those albums.
    pub size_on_disk: i64,
    /// The newest album's release date, for the scheduled refresh.
    pub newest_album: Option<NaiveDate>,
}

/// Library artists by sort name, or only `only`.
pub async fn artist_views(
    pool: &PgPool,
    only: Option<i32>,
) -> Result<Vec<ArtistView>, sqlx::Error> {
    artist_views_where(pool, only.map(|id| vec![id]).as_deref()).await
}

/// The artists of `ids` (unknown ones left out), by sort name: their
/// statistics without every other artist's (D181).
pub async fn artist_views_of(pool: &PgPool, ids: &[i32]) -> Result<Vec<ArtistView>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    artist_views_where(pool, Some(ids)).await
}

async fn artist_views_where(
    pool: &PgPool,
    ids: Option<&[i32]>,
) -> Result<Vec<ArtistView>, sqlx::Error> {
    sqlx::query_as!(
        ArtistView,
        r#"
        SELECT a.id, a.artist_metadata_id, m.foreign_artist_id, m.name, m.disambiguation,
               m.artist_type, m.status, m.genres, m.links, m.images, m.rating, m.rating_votes,
               a.clean_name, a.sort_name, m.sort_name AS metadata_sort_name, a.path,
               a.monitored, a.monitor_new_items,
               a.quality_profile_id, a.metadata_profile_id, a.added, a.last_info_sync,
               a.add_options,
               array(SELECT tag_id FROM artist_tags t WHERE t.artist_id = a.id ORDER BY 1)
                 AS "tags!",
               COALESCE(s.album_count, 0) AS "album_count!",
               COALESCE(s.track_count, 0) AS "track_count!",
               COALESCE(s.total_track_count, 0) AS "total_track_count!",
               COALESCE(s.track_file_count, 0) AS "track_file_count!",
               COALESCE((SELECT sum(f.size) FROM track_files f
                         JOIN albums al ON al.id = f.album_id
                         WHERE al.artist_metadata_id = a.artist_metadata_id
                           AND EXISTS (SELECT 1 FROM album_releases r
                                       JOIN tracks t ON t.album_release_id = r.id
                                       WHERE r.album_id = al.id AND r.monitored)), 0)::int8
                 AS "size_on_disk!",
               (SELECT max(al.release_date) FROM albums al
                WHERE al.artist_metadata_id = a.artist_metadata_id) AS newest_album
        FROM artists a
        JOIN artist_metadata m ON m.id = a.artist_metadata_id
        LEFT JOIN LATERAL (
            SELECT count(DISTINCT al.id) AS album_count,
                   count(*) FILTER (WHERE (al.monitored AND al.release_date <= current_date)
                                       OR t.track_file_id IS NOT NULL) AS track_count,
                   count(*) AS total_track_count,
                   count(t.track_file_id) AS track_file_count
            FROM albums al
            JOIN album_releases r ON r.album_id = al.id AND r.monitored
            JOIN tracks t ON t.album_release_id = r.id
            WHERE al.artist_metadata_id = a.artist_metadata_id
        ) s ON true
        WHERE $1::int4[] IS NULL OR a.id = ANY($1)
        ORDER BY a.sort_name, a.id
        "#,
        ids as Option<&[i32]>
    )
    .fetch_all(pool)
    .await
}

/// An artist's id, name and tags: what the calendar filters and names
/// albums by, without [`artist_views`]' statistics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistBrief {
    pub id: i32,
    pub name: String,
    pub tags: Vec<i32>,
}

/// Every artist as an [`ArtistBrief`].
pub async fn artist_briefs(pool: &PgPool) -> Result<Vec<ArtistBrief>, sqlx::Error> {
    sqlx::query_as!(
        ArtistBrief,
        r#"
        SELECT a.id, m.name,
               array(SELECT tag_id FROM artist_tags t WHERE t.artist_id = a.id ORDER BY 1)
                 AS "tags!"
        FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
        ORDER BY a.id
        "#
    )
    .fetch_all(pool)
    .await
}

/// Artists MusicBrainz no longer has (`status` deleted), for health:
/// name and MusicBrainz id, without `artist_views`' statistics.
pub async fn removed_artists(pool: &PgPool) -> Result<Vec<(String, String)>, sqlx::Error> {
    Ok(sqlx::query!(
        r#"
        SELECT m.name, m.foreign_artist_id
        FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
        WHERE m.status = 'deleted'
        ORDER BY a.sort_name, a.id
        "#
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|row| (row.name, row.foreign_artist_id))
    .collect())
}

/// Stores the artist's images (fanart.tv's, as `MediaCover`s).
pub async fn set_artist_images(
    pool: &PgPool,
    artist_metadata_id: i32,
    images: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE artist_metadata SET images = $2 WHERE id = $1",
        artist_metadata_id,
        images
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The library artist with this MusicBrainz id.
pub async fn artist_id_by_foreign(
    pool: &PgPool,
    foreign_artist_id: &str,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT a.id FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
           WHERE m.foreign_artist_id = $1"#,
        foreign_artist_id
    )
    .fetch_optional(pool)
    .await
}

/// What `PUT /api/v1/artist/{id}` changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistEdit {
    pub path: String,
    pub monitored: bool,
    pub monitor_new_items: String,
    pub quality_profile_id: i32,
    pub metadata_profile_id: i32,
    pub tags: Vec<i32>,
}

/// False when there is no such artist. In the caller's transaction.
pub async fn update_artist(
    transaction: &mut PgConnection,
    artist_id: i32,
    edit: &ArtistEdit,
) -> Result<bool, sqlx::Error> {
    let updated = sqlx::query!(
        r#"
        UPDATE artists SET path = $2, monitored = $3, monitor_new_items = $4,
            quality_profile_id = $5, metadata_profile_id = $6
        WHERE id = $1
        "#,
        artist_id,
        edit.path,
        edit.monitored,
        edit.monitor_new_items,
        edit.quality_profile_id,
        edit.metadata_profile_id,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();
    if updated == 0 {
        return Ok(false);
    }
    sqlx::query!("DELETE FROM artist_tags WHERE artist_id = $1", artist_id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query!(
        "INSERT INTO artist_tags (artist_id, tag_id) SELECT $1, tag FROM unnest($2::int4[]) AS tag
         ON CONFLICT DO NOTHING",
        artist_id,
        &edit.tags
    )
    .execute(&mut *transaction)
    .await?;
    Ok(true)
}

/// Removes an artist and its albums (with their releases and tracks);
/// its metadata stays, as other artists' tracks may credit it. The
/// removed artist's path, or `None` when there was no such artist. In
/// the caller's transaction, so what goes with the delete (its notice,
/// its downloads' removal; D192) commits with it.
pub async fn delete_artist(
    transaction: &mut PgConnection,
    artist_id: i32,
) -> Result<Option<String>, sqlx::Error> {
    let Some(row) = sqlx::query!(
        "DELETE FROM artists WHERE id = $1 RETURNING path, artist_metadata_id",
        artist_id
    )
    .fetch_optional(&mut *transaction)
    .await?
    else {
        return Ok(None);
    };
    sqlx::query!(
        "DELETE FROM albums WHERE artist_metadata_id = $1",
        row.artist_metadata_id
    )
    .execute(&mut *transaction)
    .await?;
    Ok(Some(row.path))
}

/// Sets the albums named monitored or not (Lidarr's
/// `ToggleAlbumsMonitoredState`), on the pool or in a transaction.
pub async fn set_albums_monitored(
    executor: impl sqlx::PgExecutor<'_>,
    album_ids: &[i32],
    monitored: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE albums SET monitored = $2 WHERE id = ANY($1)",
        album_ids,
        monitored
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// The artist's albums for its add options.
pub async fn artist_albums(
    pool: &PgPool,
    artist_metadata_id: i32,
) -> Result<Vec<StoredAlbum>, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    stored_albums(&mut connection, artist_metadata_id).await
}

/// The add options are done with (Lidarr's `RemoveAddOptions`), in the
/// caller's transaction. `false` when the artist had none left: another
/// refresh finished its add first. The row stays locked until the
/// transaction ends, so of two finishing at once only one clears them.
pub async fn clear_artist_add_options(
    connection: &mut PgConnection,
    artist_id: i32,
) -> Result<bool, sqlx::Error> {
    let cleared = sqlx::query!(
        "UPDATE artists SET add_options = NULL WHERE id = $1 AND add_options IS NOT NULL",
        artist_id
    )
    .execute(connection)
    .await?;
    Ok(cleared.rows_affected() > 0)
}

/// The artist's path and where a queued `MoveArtist` moves it to, the
/// row locked; `None` when there is no such artist.
///
/// # Errors
/// The database's.
pub async fn artist_path_for_move(
    connection: &mut PgConnection,
    artist_id: i32,
) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    Ok(sqlx::query!(
        "SELECT path, pending_path FROM artists WHERE id = $1 FOR UPDATE",
        artist_id
    )
    .fetch_optional(&mut *connection)
    .await?
    .map(|row| (row.path, row.pending_path)))
}

/// Records where a queued `MoveArtist` moves the artist's folder to.
///
/// # Errors
/// The database's.
pub async fn set_artist_pending_path(
    connection: &mut PgConnection,
    artist_id: i32,
    path: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE artists SET pending_path = $2 WHERE id = $1",
        artist_id,
        path
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Lidarr's `ArtistMovedEvent` handler: the track files under `from`
/// (an artist's old folder, cleaned) are under `to` now; their paths
/// only. A file under another artist's folder inside `from` (an artist
/// at `/music/A/B` beside one at `/music/A`) is that artist's and stays;
/// `/music/AB` never matches `/music/A`. The number changed.
///
/// # Errors
/// The database's.
pub async fn repath_track_files(
    connection: &mut PgConnection,
    from: &str,
    to: &str,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE track_files f SET path = $2 || substr(f.path, length($1) + 1)
         WHERE f.path ^@ ($1 || '/')
           AND NOT EXISTS (SELECT 1 FROM artists other
                           WHERE starts_with(other.path, $1 || '/')
                             AND starts_with(f.path, other.path || '/'))",
        from,
        to
    )
    .execute(&mut *connection)
    .await?
    .rows_affected())
}

/// Ends a move: the artist's path becomes `path` (the new folder, or the
/// old one when the move failed; Lidarr's `RevertPath`), nothing is
/// pending, and with `moved_from` the track files there follow. `false`
/// when the artist is gone.
///
/// # Errors
/// The database's.
pub async fn finish_artist_move(
    pool: &PgPool,
    artist_id: i32,
    path: &str,
    moved_from: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let done = sqlx::query!(
        "UPDATE artists SET path = $2, pending_path = NULL WHERE id = $1",
        artist_id,
        path
    )
    .execute(&mut *transaction)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    if let Some(from) = moved_from.filter(|from| *from != path) {
        repath_track_files(&mut transaction, from, path).await?;
    }
    transaction.commit().await?;
    Ok(true)
}

/// The auto tags' changes on an artist: `remove` taken off unless also
/// in `add`, `add` put on (tags that exist). True when anything changed.
pub async fn change_artist_tags(
    pool: &PgPool,
    artist_id: i32,
    add: &[i32],
    remove: &[i32],
) -> Result<bool, sqlx::Error> {
    let changed = sqlx::query_scalar!(
        r#"
        WITH removed AS (
            DELETE FROM artist_tags
            WHERE artist_id = $1 AND tag_id = ANY($3) AND NOT tag_id = ANY($2)
            RETURNING 1
        ), added AS (
            INSERT INTO artist_tags (artist_id, tag_id)
            SELECT $1, tag FROM unnest($2::int4[]) AS tag
            WHERE EXISTS (SELECT 1 FROM artists WHERE id = $1)
              AND EXISTS (SELECT 1 FROM tags WHERE id = tag)
            ON CONFLICT DO NOTHING
            RETURNING 1
        )
        SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM added) AS "changed!"
        "#,
        artist_id,
        add,
        remove,
    )
    .fetch_one(pool)
    .await?;
    Ok(changed > 0)
}

/// Sets when an artist was added (imports keep the original's).
///
/// # Errors
/// The database's.
pub async fn set_artist_added(
    pool: &PgPool,
    id: i32,
    added: chrono::DateTime<chrono::Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!("UPDATE artists SET added = $2 WHERE id = $1", id, added)
        .execute(pool)
        .await?;
    Ok(())
}

/// Any stored album's id by its MusicBrainz id (Lidarr's
/// `AlbumService.FindById`).
pub async fn album_id_by_foreign(
    pool: &PgPool,
    foreign_album_id: &str,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM albums WHERE foreign_album_id = $1",
        foreign_album_id
    )
    .fetch_optional(pool)
    .await
}

/// An album the user added (Lidarr's `AddAlbum` with `AlbumAddType.Manual`):
/// kept by refreshes, with the user's monitoring and, when asked, searched
/// after its refresh. In the caller's transaction: the album's add.
pub async fn mark_album_added(
    connection: &mut PgConnection,
    album_id: i32,
    monitored: bool,
    any_release_ok: bool,
    search_on_add: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE albums SET add_type = 'manual', monitored = $2, any_release_ok = $3,
            search_on_add = $4
        WHERE id = $1
        "#,
        album_id,
        monitored,
        any_release_ok,
        search_on_add
    )
    .execute(connection)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(
        id: i32,
        release: i32,
        recording: &str,
        position: i32,
        file: Option<i32>,
    ) -> LinkedTrack {
        LinkedTrack {
            id,
            album_release_id: release,
            foreign_track_id: format!("t{id}"),
            foreign_recording_id: recording.to_owned(),
            medium_number: 1,
            absolute_track_number: position,
            track_file_id: file,
        }
    }

    fn moved(from_track: i32, to_track: i32, track_file_id: i32) -> TrackFileMove {
        TrackFileMove {
            from_track,
            to_track,
            track_file_id,
        }
    }

    #[test]
    fn a_dropped_releases_files_go_whole_to_one_release() {
        let dropped = [
            track(1, 10, "r1", 1, Some(100)),
            track(2, 10, "r2", 2, Some(200)),
        ];
        let files: Vec<&LinkedTrack> = dropped.iter().collect();
        // Release 20 has both songs at other positions; 30 the same
        // positions with other recordings: same recordings win.
        let targets = [
            track(3, 30, "x1", 1, None),
            track(4, 30, "x2", 2, None),
            track(5, 20, "r2", 1, None),
            track(6, 20, "r1", 2, None),
        ];
        assert_eq!(
            release_file_moves(&files, &targets, &[30, 20]),
            Some((20, vec![moved(1, 6, 100), moved(2, 5, 200)])),
            "by recording first, though 30 is listed first"
        );
        assert_eq!(
            release_file_moves(&files, &targets[..2], &[30, 20]),
            Some((30, vec![moved(1, 3, 100), moved(2, 4, 200)])),
            "else by medium and position"
        );
        // One file finds no track in either: the release keeps them all.
        let short = [track(3, 30, "x1", 1, None), track(5, 20, "r2", 1, None)];
        assert_eq!(
            release_file_moves(&files, &short, &[30, 20]),
            None,
            "no release takes every file"
        );
    }

    #[test]
    fn a_file_moves_only_to_a_track_without_one() {
        let dropped = track(1, 10, "r1", 1, Some(100));
        let mut targets = vec![
            track(2, 20, "r1", 1, Some(300)),
            track(3, 20, "r9", 1, None),
        ];
        assert_eq!(
            take_file(&dropped, &mut targets, TrackMatch::Recording),
            None,
            "the same recording already has a file"
        );
        assert_eq!(
            take_file(&dropped, &mut targets, TrackMatch::RecordingOrPosition),
            Some(moved(1, 3, 100)),
            "the free track at its position"
        );
        assert_eq!(
            targets.get(1).and_then(|target| target.track_file_id),
            Some(100),
            "marked as holding it"
        );
        assert_eq!(
            take_file(&dropped, &mut targets, TrackMatch::RecordingOrPosition),
            None,
            "no free track left"
        );
        let no_file = track(4, 10, "r1", 1, None);
        assert_eq!(
            take_file(&no_file, &mut targets, TrackMatch::RecordingOrPosition),
            None,
            "nothing to move"
        );
    }
}
