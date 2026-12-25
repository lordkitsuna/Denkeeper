//! Local albums (D198, step 23b): albums MusicBrainz doesn't know,
//! stored from their files' own tags and names. Their ids, and their
//! artists', releases' and tracks', are Denkeeper's (`local-` and a
//! UUID), so the columns MusicBrainz's ids fill stay unique, and
//! migration 131 checks the `local` flags against that prefix.

use chrono::NaiveDate;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// A new local id: `local-` and a random UUID.
#[must_use]
pub fn new_local_id() -> String {
    format!("local-{}", Uuid::new_v4())
}

/// A local artist to add with its first album: not monitored, no new
/// albums monitored (there are none to find), never refreshed from
/// MusicBrainz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLocalArtist {
    pub name: String,
    /// The library's sort name (Lidarr's `NormalizeTitle`).
    pub sort_name: String,
    /// Lidarr's `CleanArtistName`.
    pub clean_name: String,
    pub path: String,
    pub quality_profile_id: i32,
    pub metadata_profile_id: i32,
    pub tags: Vec<i32>,
}

/// Whose album it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalAlbumArtist {
    /// A library artist by id, from MusicBrainz or local.
    Library(i32),
    New(NewLocalArtist),
}

/// One track of a local album, made from one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalTrack {
    /// As printed: `4`, `A1`.
    pub track_number: String,
    /// Its position on the medium.
    pub absolute_track_number: i32,
    pub title: String,
    /// Milliseconds.
    pub duration: i64,
    pub medium_number: i32,
    /// Whom the track credits. The album's artist when it is that name;
    /// else an artist already known by that name (case ignored), else a
    /// new local one.
    pub artist_name: String,
}

/// A local album with its one release.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalAlbum {
    pub artist: LocalAlbumArtist,
    pub title: String,
    /// Lidarr's `CleanArtistName` of the title.
    pub clean_title: String,
    pub release_date: Option<NaiveDate>,
    /// API v1's `MediumResource`s: `[{mediumNumber, mediumName, mediumFormat}]`.
    pub media: serde_json::Value,
    /// API v1's `MediaCover`s, `[{coverType, remoteUrl}]`.
    pub images: serde_json::Value,
    pub tracks: Vec<LocalTrack>,
}

/// What [`store_local_album`] stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredLocalAlbum {
    pub artist_id: i32,
    pub album_id: i32,
    pub release_id: i32,
    /// The tracks' ids, in the order of [`LocalAlbum::tracks`].
    pub track_ids: Vec<i32>,
}

/// In one transaction: the artist when new, metadata for track artists
/// not known yet, then the album (an `Album` with no secondary types,
/// monitored, added by hand so a refresh keeps it), its release
/// (`Official`, monitored) and its tracks.
///
/// # Errors
/// The database's: a library artist that is gone, or a new artist's
/// path another artist has.
pub async fn store_local_album(
    pool: &PgPool,
    album: &LocalAlbum,
) -> Result<StoredLocalAlbum, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let (artist_id, metadata_id, artist_name) = match &album.artist {
        LocalAlbumArtist::Library(id) => {
            let row = sqlx::query!(
                r#"
                SELECT a.id, a.artist_metadata_id, m.name
                FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
                WHERE a.id = $1
                "#,
                id
            )
            .fetch_one(&mut *transaction)
            .await?;
            (row.id, row.artist_metadata_id, row.name)
        }
        LocalAlbumArtist::New(artist) => {
            let metadata_id =
                insert_local_metadata(&mut transaction, &artist.name, &artist.name).await?;
            let id = insert_local_artist(&mut transaction, metadata_id, artist).await?;
            (id, metadata_id, artist.name.clone())
        }
    };

    let mut credited: Vec<(String, i32)> = vec![(artist_name.to_lowercase(), metadata_id)];
    let mut track_artists = Vec::with_capacity(album.tracks.len());
    for track in &album.tracks {
        let key = track.artist_name.to_lowercase();
        let known = credited
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, id)| *id);
        let id = match known {
            Some(id) => id,
            None => {
                let id = credited_metadata(&mut transaction, &track.artist_name).await?;
                credited.push((key, id));
                id
            }
        };
        track_artists.push(id);
    }

    let album_id = sqlx::query_scalar!(
        r#"
        INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title,
            release_date, album_type, secondary_types, monitored, any_release_ok, images,
            add_type, local)
        VALUES ($1, $2, $3, $4, $5, 'Album', '{}', true, true, $6, 'manual', true)
        RETURNING id
        "#,
        metadata_id,
        new_local_id(),
        album.title,
        album.clean_title,
        album.release_date,
        album.images,
    )
    .fetch_one(&mut *transaction)
    .await?;
    let duration: i64 = album.tracks.iter().map(|track| track.duration).sum();
    let track_count = i32::try_from(album.tracks.len()).unwrap_or(i32::MAX);
    let release_id = sqlx::query_scalar!(
        r#"
        INSERT INTO album_releases (album_id, foreign_release_id, title, status, duration,
            release_date, media, track_count, monitored)
        VALUES ($1, $2, $3, 'Official', $4, $5, $6, $7, true)
        RETURNING id
        "#,
        album_id,
        new_local_id(),
        album.title,
        duration,
        album.release_date,
        album.media,
        track_count,
    )
    .fetch_one(&mut *transaction)
    .await?;
    let mut track_ids = Vec::with_capacity(album.tracks.len());
    for (track, artist) in album.tracks.iter().zip(track_artists) {
        let id = sqlx::query_scalar!(
            r#"
            INSERT INTO tracks (album_release_id, foreign_track_id, foreign_recording_id,
                artist_metadata_id, track_number, absolute_track_number, title, duration,
                medium_number)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            RETURNING id
            "#,
            release_id,
            new_local_id(),
            new_local_id(),
            artist,
            track.track_number,
            track.absolute_track_number,
            track.title,
            track.duration,
            track.medium_number,
        )
        .fetch_one(&mut *transaction)
        .await?;
        track_ids.push(id);
    }
    transaction.commit().await?;
    tracing::info!(
        album_id,
        artist_id,
        title = %album.title,
        tracks = track_ids.len(),
        "local album added"
    );
    Ok(StoredLocalAlbum {
        artist_id,
        album_id,
        release_id,
        track_ids,
    })
}

async fn insert_local_metadata(
    connection: &mut PgConnection,
    name: &str,
    sort_name: &str,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO artist_metadata (foreign_artist_id, name, sort_name, local)
        VALUES ($1, $2, $3, true)
        RETURNING id
        "#,
        new_local_id(),
        name,
        sort_name,
    )
    .fetch_one(connection)
    .await
}

async fn insert_local_artist(
    connection: &mut PgConnection,
    metadata_id: i32,
    artist: &NewLocalArtist,
) -> Result<i32, sqlx::Error> {
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO artists (artist_metadata_id, clean_name, sort_name, path, monitored,
            monitor_new_items, quality_profile_id, metadata_profile_id)
        VALUES ($1, $2, $3, $4, false, 'none', $5, $6)
        RETURNING id
        "#,
        metadata_id,
        artist.clean_name,
        artist.sort_name,
        artist.path,
        artist.quality_profile_id,
        artist.metadata_profile_id,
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

/// A track artist's metadata by name: a known one (a library artist's
/// first), else a new local one.
async fn credited_metadata(connection: &mut PgConnection, name: &str) -> Result<i32, sqlx::Error> {
    let known = sqlx::query_scalar!(
        r#"
        SELECT m.id FROM artist_metadata m
        WHERE lower(m.name) = lower($1)
        ORDER BY EXISTS (SELECT 1 FROM artists a WHERE a.artist_metadata_id = m.id) DESC, m.id
        LIMIT 1
        "#,
        name
    )
    .fetch_optional(&mut *connection)
    .await?;
    match known {
        Some(id) => Ok(id),
        None => insert_local_metadata(connection, name, name).await,
    }
}

/// Sets an album's images (`[{coverType, remoteUrl}]`): a cover kept
/// from the album's own folder, or found in the Cover Art Archive though
/// MusicBrainz listed none.
///
/// # Errors
/// The database's.
pub async fn set_album_images(
    pool: &PgPool,
    album_id: i32,
    images: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE albums SET images = $2 WHERE id = $1",
        album_id,
        images
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_ids_carry_the_prefix_the_schema_checks() {
        let id = new_local_id();
        assert!(id.starts_with("local-"), "{id}");
        assert_eq!(id.len(), "local-".len() + 36, "a hyphenated UUID: {id}");
        assert_ne!(new_local_id(), id, "each one new");
    }
}
