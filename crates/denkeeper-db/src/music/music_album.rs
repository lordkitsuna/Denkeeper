//! Library albums as the API shows them (D177): an album of a library
//! artist with its releases and Lidarr's album statistics, and the
//! album edits `/api/v1/album` makes.

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgConnection, PgPool};

/// A release of an album.
#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseView {
    pub id: i32,
    pub album_id: i32,
    pub foreign_release_id: String,
    pub title: String,
    pub status: String,
    /// Milliseconds.
    pub duration: i64,
    pub track_count: i32,
    /// API v1's `MediumResource`s.
    pub media: serde_json::Value,
    pub disambiguation: String,
    pub countries: Vec<String>,
    pub labels: Vec<String>,
    pub monitored: bool,
}

/// An album of a library artist; `releases` filled by [`album_views`].
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumView {
    pub id: i32,
    pub artist_id: i32,
    pub foreign_album_id: String,
    pub title: String,
    pub disambiguation: String,
    pub release_date: Option<NaiveDate>,
    pub album_type: String,
    pub secondary_types: Vec<String>,
    /// API v1's `MediaCover`s, `[{coverType, remoteUrl}]`.
    pub images: serde_json::Value,
    pub monitored: bool,
    pub any_release_ok: bool,
    /// The artist's quality profile (Lidarr's album `ProfileId`).
    pub profile_id: i32,
    /// Lidarr's album statistics over its monitored release: tracks
    /// counted when they have a file, or the album is monitored and
    /// released.
    pub track_count: i64,
    pub total_track_count: i64,
    pub track_file_count: i64,
    /// Bytes of the album's track files.
    pub size_on_disk: i64,
    pub releases: Vec<ReleaseView>,
}

/// Which albums [`album_views`] reads; all `None` reads every album of
/// a library artist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlbumSelection {
    pub artist_id: Option<i32>,
    pub album_ids: Option<Vec<i32>>,
    pub foreign_album_id: Option<String>,
    /// Released on or after (an album without a date isn't).
    pub released_from: Option<NaiveDate>,
    /// Released on or before.
    pub released_to: Option<NaiveDate>,
    /// Only monitored albums of monitored artists (Lidarr's calendar).
    pub monitored_only: bool,
}

/// Albums of library artists by release date, then id, with their
/// releases.
pub async fn album_views(
    pool: &PgPool,
    selection: &AlbumSelection,
) -> Result<Vec<AlbumView>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT al.id, a.id AS artist_id, al.foreign_album_id, al.title, al.disambiguation,
               al.release_date, al.album_type, al.secondary_types, al.images, al.monitored,
               al.any_release_ok, a.quality_profile_id AS profile_id,
               stats.wanted AS "track_count!", stats.total AS "total_track_count!",
               stats.with_files AS "track_file_count!",
               COALESCE((SELECT sum(f.size) FROM track_files f WHERE f.album_id = al.id), 0)::int8
                 AS "size_on_disk!"
        FROM albums al JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        CROSS JOIN LATERAL (
            SELECT count(*) AS total,
                   count(*) FILTER (WHERE (al.monitored AND al.release_date <= current_date)
                                       OR t.track_file_id IS NOT NULL) AS wanted,
                   count(t.track_file_id) AS with_files
            FROM album_releases r
            JOIN tracks t ON t.album_release_id = r.id
            WHERE r.album_id = al.id AND r.monitored
        ) stats
        WHERE ($1::int4 IS NULL OR a.id = $1)
          AND ($2::int4[] IS NULL OR al.id = ANY($2))
          AND ($3::text IS NULL OR al.foreign_album_id = $3)
          AND ($4::date IS NULL OR al.release_date >= $4)
          AND ($5::date IS NULL OR al.release_date <= $5)
          AND (NOT $6 OR (al.monitored AND a.monitored))
        ORDER BY al.release_date NULLS FIRST, al.id
        "#,
        selection.artist_id,
        selection.album_ids.as_deref(),
        selection.foreign_album_id,
        selection.released_from,
        selection.released_to,
        selection.monitored_only,
    )
    .fetch_all(pool)
    .await?;
    let ids: Vec<i32> = rows.iter().map(|row| row.id).collect();
    let releases = sqlx::query_as!(
        ReleaseView,
        r#"
        SELECT id, album_id, foreign_release_id, title, status, duration, track_count, media,
               disambiguation, countries, labels, monitored
        FROM album_releases WHERE album_id = ANY($1) ORDER BY album_id, id
        "#,
        &ids
    )
    .fetch_all(pool)
    .await?;
    // Grouped once: a filter per album was albums × releases.
    let mut by_album: std::collections::HashMap<i32, Vec<ReleaseView>> =
        std::collections::HashMap::new();
    for release in releases {
        by_album.entry(release.album_id).or_default().push(release);
    }
    Ok(rows
        .into_iter()
        .map(|row| AlbumView {
            releases: by_album.remove(&row.id).unwrap_or_default(),
            id: row.id,
            artist_id: row.artist_id,
            foreign_album_id: row.foreign_album_id,
            title: row.title,
            disambiguation: row.disambiguation,
            release_date: row.release_date,
            album_type: row.album_type,
            secondary_types: row.secondary_types,
            images: row.images,
            monitored: row.monitored,
            any_release_ok: row.any_release_ok,
            profile_id: row.profile_id,
            track_count: row.track_count,
            total_track_count: row.total_track_count,
            track_file_count: row.track_file_count,
            size_on_disk: row.size_on_disk,
        })
        .collect())
}

/// Sets the albums' monitoring; the ids that exist.
pub async fn set_album_monitoring(
    pool: &PgPool,
    album_ids: &[i32],
    monitored: bool,
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "UPDATE albums SET monitored = $2 WHERE id = ANY($1) RETURNING id",
        album_ids,
        monitored
    )
    .fetch_all(pool)
    .await
}

/// What `PUT /api/v1/album/{id}` changes: the album's flags and which
/// of its releases is monitored (`None` keeps it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumEdit {
    pub monitored: bool,
    pub any_release_ok: bool,
    pub monitored_release: Option<i32>,
}

/// False when there is no such album. A release that isn't the album's
/// is ignored.
pub async fn update_album(
    pool: &PgPool,
    album_id: i32,
    edit: &AlbumEdit,
) -> Result<bool, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        "UPDATE albums SET monitored = $2, any_release_ok = $3 WHERE id = $1",
        album_id,
        edit.monitored,
        edit.any_release_ok
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();
    if updated == 0 {
        return Ok(false);
    }
    if let Some(release) = edit.monitored_release {
        let owned = sqlx::query_scalar!(
            "SELECT id FROM album_releases WHERE id = $1 AND album_id = $2",
            release,
            album_id
        )
        .fetch_optional(&mut *transaction)
        .await?;
        if owned.is_some() {
            sqlx::query!(
                "UPDATE album_releases SET monitored = false WHERE album_id = $1 AND monitored",
                album_id
            )
            .execute(&mut *transaction)
            .await?;
            sqlx::query!(
                "UPDATE album_releases SET monitored = true WHERE id = $1",
                release
            )
            .execute(&mut *transaction)
            .await?;
        }
    }
    transaction.commit().await?;
    Ok(true)
}

/// Removes an album with its releases and tracks; `None` when there was
/// none. With `delete_files` its track files' records go too, and their
/// paths are returned for the caller to remove from disk; without, the
/// files stay as unmapped ones (Lidarr's `UnlinkFilesByAlbum`). A refresh
/// brings the album back while MusicBrainz lists it (Lidarr's exclusion
/// comes with the music lists).
///
/// # Errors
/// The database's.
pub async fn delete_album(
    pool: &PgPool,
    album_id: i32,
    delete_files: bool,
) -> Result<Option<Vec<String>>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let paths = delete_album_in(&mut transaction, album_id, delete_files).await?;
    if paths.is_some() {
        transaction.commit().await?;
    }
    Ok(paths)
}

/// [`delete_album`] in the caller's transaction, so what goes with the
/// delete (an import list exclusion, the delete's notice) commits with
/// it; the caller commits, and rolls back on `None`.
///
/// # Errors
/// The database's.
pub async fn delete_album_in(
    transaction: &mut PgConnection,
    album_id: i32,
    delete_files: bool,
) -> Result<Option<Vec<String>>, sqlx::Error> {
    let paths = if delete_files {
        sqlx::query_scalar!(
            "DELETE FROM track_files WHERE album_id = $1 RETURNING path",
            album_id
        )
        .fetch_all(&mut *transaction)
        .await?
    } else {
        Vec::new()
    };
    let deleted = sqlx::query!("DELETE FROM albums WHERE id = $1", album_id)
        .execute(&mut *transaction)
        .await?
        .rows_affected();
    if deleted == 0 {
        return Ok(None);
    }
    Ok(Some(paths))
}

/// Each artist's next and last monitored albums (Lidarr's
/// `GetNextAlbums` and `GetLastAlbums`): the first released after today,
/// the latest released by today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextLastAlbums {
    pub artist_id: i32,
    pub next: Option<i32>,
    pub last: Option<i32>,
}

/// Each artist's next and last monitored albums; only `only`'s when given.
pub async fn next_and_last_albums(
    pool: &PgPool,
    only: Option<&[i32]>,
) -> Result<Vec<NextLastAlbums>, sqlx::Error> {
    sqlx::query_as!(
        NextLastAlbums,
        r#"
        SELECT a.id AS "artist_id!",
               (SELECT al.id FROM albums al
                WHERE al.artist_metadata_id = a.artist_metadata_id AND al.monitored
                  AND al.release_date > current_date
                ORDER BY al.release_date, al.id LIMIT 1) AS next,
               (SELECT al.id FROM albums al
                WHERE al.artist_metadata_id = a.artist_metadata_id AND al.monitored
                  AND al.release_date <= current_date
                ORDER BY al.release_date DESC, al.id LIMIT 1) AS last
        FROM artists a
        WHERE $1::int4[] IS NULL OR a.id = ANY($1)
        "#,
        only
    )
    .fetch_all(pool)
    .await
}

/// Every album's id, for removing the covers of albums that are gone.
pub async fn album_ids(pool: &PgPool) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!("SELECT id FROM albums ORDER BY id")
        .fetch_all(pool)
        .await
}

/// A track as `/api/v1/track` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackView {
    pub id: i32,
    /// The album's artist (Lidarr's `Track.Artist`), not a guest the
    /// track credits.
    pub artist_id: i32,
    pub album_id: i32,
    pub album_release_id: i32,
    pub foreign_track_id: String,
    pub foreign_recording_id: String,
    pub absolute_track_number: i32,
    pub track_number: String,
    pub title: String,
    /// Milliseconds.
    pub duration: i64,
    pub medium_number: i32,
    pub track_file_id: Option<i32>,
}

/// Which tracks [`track_views`] reads (Lidarr's `GetTracks` order of
/// precedence is the caller's).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TrackSelection {
    /// The tracks of the artist's albums' monitored releases.
    Artist(i32),
    /// The album's monitored release's.
    Album(i32),
    /// Any one release's.
    Release(i32),
    Ids(Vec<i32>),
    #[default]
    None,
}

/// Tracks by medium and position.
pub async fn track_views(
    pool: &PgPool,
    selection: &TrackSelection,
) -> Result<Vec<TrackView>, sqlx::Error> {
    let (artist, album, release, ids) = match selection {
        TrackSelection::Artist(id) => (Some(*id), None, None, None),
        TrackSelection::Album(id) => (None, Some(*id), None, None),
        TrackSelection::Release(id) => (None, None, Some(*id), None),
        TrackSelection::Ids(ids) => (None, None, None, Some(ids.as_slice())),
        TrackSelection::None => return Ok(Vec::new()),
    };
    sqlx::query_as!(
        TrackView,
        r#"
        SELECT t.id, a.id AS artist_id, al.id AS album_id, r.id AS album_release_id,
               t.foreign_track_id, t.foreign_recording_id, t.absolute_track_number,
               t.track_number, t.title, t.duration, t.medium_number, t.track_file_id
        FROM tracks t
        JOIN album_releases r ON r.id = t.album_release_id
        JOIN albums al ON al.id = r.album_id
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE ($1::int4 IS NULL OR (a.id = $1 AND r.monitored))
          AND ($2::int4 IS NULL OR (al.id = $2 AND r.monitored))
          AND ($3::int4 IS NULL OR r.id = $3)
          AND ($4::int4[] IS NULL OR t.id = ANY($4))
        ORDER BY al.id, r.id, t.medium_number, t.absolute_track_number, t.id
        "#,
        artist,
        album,
        release,
        ids,
    )
    .fetch_all(pool)
    .await
}

/// Lidarr's `UpdateLastSearchTime`: the albums were searched for at
/// `searched` (at least one indexer was asked).
pub async fn set_album_last_search(
    pool: &PgPool,
    album_ids: &[i32],
    searched: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE albums SET last_search_time = $2 WHERE id = ANY($1)",
        album_ids,
        searched,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Sets the album's "any release ok" (Lidarr's manual import turns it
/// off when the user's release is to stay).
///
/// # Errors
/// The database's.
pub async fn set_album_any_release_ok(
    pool: &PgPool,
    album_id: i32,
    any_release_ok: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE albums SET any_release_ok = $2 WHERE id = $1",
        album_id,
        any_release_ok
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// An album as a picker lists it (D267).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumChoice {
    pub artist_id: i32,
    pub artist_name: String,
    /// The artist's own sort name, lowercased by the caller.
    pub artist_sort_name: String,
    pub album_id: i32,
    pub title: String,
    pub release_date: Option<NaiveDate>,
}

/// Every album of the library's artists, with only what a picker shows:
/// Manual Import read the whole artist and album resources for it.
pub async fn album_choices(pool: &PgPool) -> Result<Vec<AlbumChoice>, sqlx::Error> {
    sqlx::query_as!(
        AlbumChoice,
        r#"
        SELECT ar.id AS artist_id, m.name AS artist_name, ar.sort_name AS artist_sort_name,
               al.id AS album_id, al.title, al.release_date
        FROM albums al
        JOIN artists ar ON ar.artist_metadata_id = al.artist_metadata_id
        JOIN artist_metadata m ON m.id = ar.artist_metadata_id
        ORDER BY ar.id, al.id
        "#
    )
    .fetch_all(pool)
    .await
}
