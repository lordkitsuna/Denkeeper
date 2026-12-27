//! Artists, their metadata, albums, releases and tracks (D177), as
//! Lidarr keeps them: metadata is its own row, shared by the library's
//! artist and every track crediting it; albums and tracks point at
//! metadata. A refresh writes through these in one transaction.

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgConnection, PgPool};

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

/// Deletes one album, with its releases and tracks.
pub async fn delete_album_row(
    connection: &mut PgConnection,
    album_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM albums WHERE id = $1", album_id)
        .execute(connection)
        .await?;
    Ok(())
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
/// `AlbumDeletedEvent`) is read while they are there.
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

/// Adds or updates an album, then its releases and their tracks.
/// `monitored_if_new` applies only to a new album; a stored one keeps
/// its flag. One release ends up monitored (Lidarr's
/// `MonitorSingleRelease`): of the monitored ones (the stored ones'
/// flags, MusicBrainz's choice for new ones; all when none is) the one
/// with most tracks, the first of equals.
pub async fn write_album(
    connection: &mut PgConnection,
    artist_metadata_id: i32,
    album: &AlbumInput,
    monitored_if_new: bool,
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

    let keep: Vec<String> = album
        .releases
        .iter()
        .map(|release| release.foreign_release_id.clone())
        .collect();
    sqlx::query!(
        "DELETE FROM album_releases WHERE album_id = $1 AND NOT (foreign_release_id = ANY($2))",
        album_id,
        &keep
    )
    .execute(&mut *connection)
    .await?;
    let stored: Vec<(String, bool)> = sqlx::query!(
        "SELECT foreign_release_id, monitored FROM album_releases WHERE album_id = $1",
        album_id
    )
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .map(|row| (row.foreign_release_id, row.monitored))
    .collect();
    // Upstream's order: monitored ones first considered, most tracks wins.
    let flags: Vec<bool> = album
        .releases
        .iter()
        .map(|release| {
            stored
                .iter()
                .find(|(id, _)| *id == release.foreign_release_id)
                .map_or(release.monitored, |(_, monitored)| *monitored)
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
    for (at, release) in album.releases.iter().enumerate() {
        write_release(connection, album_id, release, chosen == Some(at)).await?;
    }
    Ok(album_id)
}

async fn write_release(
    connection: &mut PgConnection,
    album_id: i32,
    release: &ReleaseInput,
    monitored: bool,
) -> Result<(), sqlx::Error> {
    let track_count = i32::try_from(release.tracks.len()).unwrap_or(i32::MAX);
    let release_id = sqlx::query_scalar!(
        r#"
        INSERT INTO album_releases (album_id, foreign_release_id, title, status, duration,
            labels, countries, disambiguation, release_date, media, track_count, monitored)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
        ON CONFLICT (foreign_release_id) DO UPDATE SET
            album_id = EXCLUDED.album_id, title = EXCLUDED.title, status = EXCLUDED.status,
            duration = EXCLUDED.duration, labels = EXCLUDED.labels,
            countries = EXCLUDED.countries, disambiguation = EXCLUDED.disambiguation,
            release_date = EXCLUDED.release_date, media = EXCLUDED.media,
            track_count = EXCLUDED.track_count, monitored = EXCLUDED.monitored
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
        monitored,
    )
    .fetch_one(&mut *connection)
    .await?;

    let tracks = &release.tracks;
    let ids: Vec<String> = tracks.iter().map(|t| t.foreign_track_id.clone()).collect();
    sqlx::query!(
        "DELETE FROM tracks WHERE album_release_id = $1 AND NOT (foreign_track_id = ANY($2))",
        release_id,
        &ids
    )
    .execute(&mut *connection)
    .await?;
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
    .execute(connection)
    .await?;
    Ok(())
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
/// `ToggleAlbumsMonitoredState`).
pub async fn set_albums_monitored(
    pool: &PgPool,
    album_ids: &[i32],
    monitored: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE albums SET monitored = $2 WHERE id = ANY($1)",
        album_ids,
        monitored
    )
    .execute(pool)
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

/// The add options are done with (Lidarr's `RemoveAddOptions`).
pub async fn clear_artist_add_options(pool: &PgPool, artist_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE artists SET add_options = NULL WHERE id = $1",
        artist_id
    )
    .execute(pool)
    .await?;
    Ok(())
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
/// only. The number changed.
///
/// # Errors
/// The database's.
pub async fn repath_track_files(
    connection: &mut PgConnection,
    from: &str,
    to: &str,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE track_files SET path = $2 || substr(path, length($1) + 1)
         WHERE starts_with(path, $1 || '/')",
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
/// after its refresh.
pub async fn mark_album_added(
    pool: &PgPool,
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
    .execute(pool)
    .await?;
    Ok(())
}
