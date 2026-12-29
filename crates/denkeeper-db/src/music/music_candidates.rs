//! Library releases as identification reads them (Lidarr's
//! `CandidateService` over the database; D177): a release by its
//! MusicBrainz id, an album's releases, and releases with their album,
//! artist and tracks; what import decisions read of an album, and what
//! naming and importing a release's files read and change.

use chrono::{Datelike, NaiveDate};
use denkeeper_matching::iso_countries::find_iso_country;
use denkeeper_matching::music_distance::{CandidateRelease, CandidateTrack};
use denkeeper_organizer::track_file_name_builder::{
    NamingAlbum, NamingArtist, NamingMedium, NamingTrack,
};
use serde_json::Value;
use sqlx::{PgConnection, PgExecutor, PgPool};

/// A library release in identification's shape, with the ids the
/// import needs.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryRelease {
    pub id: i32,
    pub album_id: i32,
    /// The library artist of the album.
    pub artist_id: i32,
    /// The tracks' ids, in the order of `release.tracks`.
    pub track_ids: Vec<i32>,
    pub release: CandidateRelease,
}

/// A release found by its MusicBrainz id (Lidarr's
/// `GetReleaseByForeignReleaseId`): its id, album and artist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseIds {
    pub id: i32,
    pub album_id: i32,
    pub artist_id: i32,
}

/// The library release with MusicBrainz id `foreign`.
///
/// # Errors
/// The database's.
pub async fn release_by_foreign_id(
    pool: &PgPool,
    foreign: &str,
) -> Result<Option<ReleaseIds>, sqlx::Error> {
    sqlx::query_as!(
        ReleaseIds,
        r#"
        SELECT r.id, r.album_id, a.id AS artist_id
        FROM album_releases r
        JOIN albums al ON al.id = r.album_id
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE r.foreign_release_id = $1
        "#,
        foreign
    )
    .fetch_optional(pool)
    .await
}

/// An album's releases (Lidarr's `GetReleasesByAlbum`) as id and track
/// count, by id.
///
/// # Errors
/// The database's.
pub async fn album_release_counts(
    pool: &PgPool,
    album_id: i32,
) -> Result<Vec<(i32, i32)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT id, track_count FROM album_releases WHERE album_id = $1 ORDER BY id",
        album_id
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.id, row.track_count))
        .collect())
}

/// A release with tracks of some recordings (Lidarr's
/// `FindByRecordingId`): its ids, track count and every track's
/// recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingRelease {
    pub id: i32,
    pub album_id: i32,
    pub artist_id: i32,
    pub track_count: i32,
    pub recording_ids: Vec<String>,
}

/// The library releases with a track of one of `recording_ids`, by id.
///
/// # Errors
/// The database's.
pub async fn releases_by_recording_ids(
    pool: &PgPool,
    recording_ids: &[String],
) -> Result<Vec<RecordingRelease>, sqlx::Error> {
    sqlx::query_as!(
        RecordingRelease,
        r#"
        SELECT r.id, r.album_id, a.id AS artist_id, r.track_count,
               ARRAY(SELECT t.foreign_recording_id FROM tracks t
                     WHERE t.album_release_id = r.id ORDER BY t.id) AS "recording_ids!"
        FROM album_releases r
        JOIN albums al ON al.id = r.album_id
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE r.id IN (SELECT album_release_id FROM tracks
                       WHERE foreign_recording_id = ANY($1))
        ORDER BY r.id
        "#,
        recording_ids
    )
    .fetch_all(pool)
    .await
}

/// The releases with ids `ids`, in that order (unknown ids skipped):
/// their album and artist, their media's formats, countries by name as
/// Lidarr's metadata has them, and their tracks by medium and number
/// with each track's artist.
///
/// # Errors
/// The database's.
pub async fn library_releases(
    pool: &PgPool,
    ids: &[i32],
) -> Result<Vec<LibraryRelease>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT r.id, r.album_id, a.id AS artist_id, r.foreign_release_id, r.title,
               r.disambiguation, r.release_date, r.media, r.countries, r.labels,
               al.title AS album_title, al.release_date AS album_release_date,
               m.foreign_artist_id, m.name AS artist_name
        FROM album_releases r
        JOIN albums al ON al.id = r.album_id
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        JOIN artist_metadata m ON m.id = al.artist_metadata_id
        WHERE r.id = ANY($1)
        "#,
        ids
    )
    .fetch_all(pool)
    .await?;
    let tracks = sqlx::query!(
        r#"
        SELECT t.id, t.album_release_id, t.title, t.duration, t.absolute_track_number,
               t.medium_number, t.foreign_recording_id, m.name AS artist_name
        FROM tracks t JOIN artist_metadata m ON m.id = t.artist_metadata_id
        WHERE t.album_release_id = ANY($1)
        ORDER BY t.album_release_id, t.medium_number, t.absolute_track_number, t.id
        "#,
        ids
    )
    .fetch_all(pool)
    .await?;
    let mut releases = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(row) = rows.iter().find(|row| row.id == *id) else {
            continue;
        };
        let (track_ids, candidate_tracks): (Vec<i32>, Vec<CandidateTrack>) = tracks
            .iter()
            .filter(|track| track.album_release_id == row.id)
            .map(|track| {
                (
                    track.id,
                    CandidateTrack {
                        title: track.title.clone(),
                        duration: track.duration,
                        absolute_track_number: track.absolute_track_number,
                        medium_number: track.medium_number,
                        foreign_recording_id: track.foreign_recording_id.clone(),
                        old_foreign_recording_ids: Vec::new(),
                        artist_name: track.artist_name.clone(),
                    },
                )
            })
            .unzip();
        releases.push(LibraryRelease {
            id: row.id,
            album_id: row.album_id,
            artist_id: row.artist_id,
            track_ids,
            release: CandidateRelease {
                foreign_release_id: row.foreign_release_id.clone(),
                old_foreign_release_ids: Vec::new(),
                title: row.title.clone(),
                disambiguation: row.disambiguation.clone(),
                release_date: row.release_date,
                media_formats: media_formats(&row.media),
                countries: row
                    .countries
                    .iter()
                    .map(|code| {
                        find_iso_country(code).map_or_else(|| code.clone(), |c| c.name.to_owned())
                    })
                    .collect(),
                labels: row.labels.clone(),
                album_title: row.album_title.clone(),
                album_release_date: row.album_release_date,
                album_artist_foreign_id: row.foreign_artist_id.clone(),
                album_artist_name: row.artist_name.clone(),
                tracks: candidate_tracks,
            },
        });
    }
    Ok(releases)
}

/// The media's formats by medium number.
fn media_formats(media: &Value) -> Vec<String> {
    let mut media: Vec<(i64, String)> = media
        .as_array()
        .map(|media| {
            media
                .iter()
                .map(|medium| {
                    (
                        medium["mediumNumber"].as_i64().unwrap_or(0),
                        medium["mediumFormat"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    media.sort_by_key(|(number, _)| *number);
    media.into_iter().map(|(_, format)| format).collect()
}

/// What Lidarr's import specifications read of an album: its artist,
/// its releases and their tracks with the files holding them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumImportFacts {
    pub album_id: i32,
    pub artist_id: i32,
    pub artist_path: String,
    pub quality_profile_id: i32,
    pub any_release_ok: bool,
    /// `(release id, monitored)`, by id.
    pub releases: Vec<(i32, bool)>,
    /// `(track id, release id, track file id)`, by id.
    pub tracks: Vec<(i32, i32, Option<i32>)>,
}

/// `album_id`'s facts; `None` when there is no such album or its artist
/// isn't in the library.
///
/// # Errors
/// The database's.
pub async fn album_import_facts(
    pool: &PgPool,
    album_id: i32,
) -> Result<Option<AlbumImportFacts>, sqlx::Error> {
    let Some(album) = sqlx::query!(
        r#"
        SELECT al.id, ar.id AS artist_id, ar.path, ar.quality_profile_id, al.any_release_ok
        FROM albums al JOIN artists ar ON ar.artist_metadata_id = al.artist_metadata_id
        WHERE al.id = $1
        "#,
        album_id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let releases = sqlx::query!(
        "SELECT id, monitored FROM album_releases WHERE album_id = $1 ORDER BY id",
        album_id
    )
    .fetch_all(pool)
    .await?;
    let tracks = sqlx::query!(
        r#"
        SELECT t.id, t.album_release_id, t.track_file_id
        FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
        WHERE r.album_id = $1
        ORDER BY t.id
        "#,
        album_id
    )
    .fetch_all(pool)
    .await?;
    Ok(Some(AlbumImportFacts {
        album_id: album.id,
        artist_id: album.artist_id,
        artist_path: album.path,
        quality_profile_id: album.quality_profile_id,
        any_release_ok: album.any_release_ok,
        releases: releases
            .into_iter()
            .map(|row| (row.id, row.monitored))
            .collect(),
        tracks: tracks
            .into_iter()
            .map(|row| (row.id, row.album_release_id, row.track_file_id))
            .collect(),
    }))
}

/// What naming a release's files reads: its artist, album, media and
/// tracks (each with its own artist).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNaming {
    pub release_id: i32,
    pub album_id: i32,
    pub artist_id: i32,
    pub artist_path: String,
    /// The album's release date.
    pub release_date: Option<chrono::NaiveDate>,
    pub artist: NamingArtist,
    pub album: NamingAlbum,
    pub media: Vec<NamingMedium>,
    /// `(track id, track)`, by id.
    pub tracks: Vec<(i32, NamingTrack)>,
}

/// `release_id`'s naming inputs; `None` when there is no such release or
/// its artist isn't in the library. Albums carry no genres here.
///
/// # Errors
/// The database's.
pub async fn release_naming(
    pool: &PgPool,
    release_id: i32,
) -> Result<Option<ReleaseNaming>, sqlx::Error> {
    let Some(row) = sqlx::query!(
        r#"
        SELECT r.id, r.media, al.id AS album_id, al.title, al.disambiguation, al.album_type,
               al.secondary_types, al.foreign_album_id, al.release_date, ar.id AS artist_id, ar.path,
               m.name, m.sort_name, m.disambiguation AS artist_disambiguation, m.genres,
               m.foreign_artist_id
        FROM album_releases r
        JOIN albums al ON al.id = r.album_id
        JOIN artist_metadata m ON m.id = al.artist_metadata_id
        JOIN artists ar ON ar.artist_metadata_id = m.id
        WHERE r.id = $1
        "#,
        release_id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let tracks = sqlx::query!(
        r#"
        SELECT t.id, t.title, t.absolute_track_number, t.medium_number, m.name, m.sort_name,
               m.disambiguation, m.genres, m.foreign_artist_id
        FROM tracks t JOIN artist_metadata m ON m.id = t.artist_metadata_id
        WHERE t.album_release_id = $1
        ORDER BY t.id
        "#,
        release_id
    )
    .fetch_all(pool)
    .await?;
    let media = row
        .media
        .as_array()
        .map(|media| {
            media
                .iter()
                .map(|medium| NamingMedium {
                    number: medium["mediumNumber"]
                        .as_i64()
                        .and_then(|number| i32::try_from(number).ok())
                        .unwrap_or(0),
                    name: medium["mediumName"].as_str().unwrap_or_default().to_owned(),
                    format: medium["mediumFormat"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Some(ReleaseNaming {
        release_id: row.id,
        album_id: row.album_id,
        artist_id: row.artist_id,
        artist_path: row.path,
        release_date: row.release_date,
        artist: NamingArtist {
            name: row.name,
            sort_name: row.sort_name,
            disambiguation: Some(row.artist_disambiguation),
            genres: row.genres,
            foreign_artist_id: row.foreign_artist_id,
        },
        album: NamingAlbum {
            title: row.title,
            disambiguation: Some(row.disambiguation),
            album_type: row.album_type,
            secondary_types: row.secondary_types,
            genres: Vec::new(),
            foreign_album_id: row.foreign_album_id,
            release_year: row.release_date.map(|date| date.year()),
        },
        media,
        tracks: tracks
            .into_iter()
            .map(|track| {
                (
                    track.id,
                    NamingTrack {
                        title: track.title,
                        absolute_track_number: track.absolute_track_number,
                        medium_number: track.medium_number,
                        artist: Some(NamingArtist {
                            name: track.name,
                            sort_name: track.sort_name,
                            disambiguation: Some(track.disambiguation),
                            genres: track.genres,
                            foreign_artist_id: track.foreign_artist_id,
                        }),
                    },
                )
            })
            .collect(),
    }))
}

/// Makes `release_id` its album's monitored release (Lidarr's
/// `SetMonitored`), in the caller's transaction; false when there is no
/// such release.
///
/// # Errors
/// The database's.
pub async fn set_monitored_release(
    connection: &mut PgConnection,
    release_id: i32,
) -> Result<bool, sqlx::Error> {
    let Some(album_id) = sqlx::query_scalar!(
        "SELECT album_id FROM album_releases WHERE id = $1",
        release_id
    )
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(false);
    };
    sqlx::query!(
        "UPDATE album_releases SET monitored = false WHERE album_id = $1 AND monitored AND id <> $2",
        album_id,
        release_id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "UPDATE album_releases SET monitored = true WHERE id = $1",
        release_id
    )
    .execute(&mut *connection)
    .await?;
    Ok(true)
}

/// Forgets the track file of no track recorded at `path`, if any: an
/// import moving the file away records it again at its new path (D224).
///
/// # Errors
/// The database's.
pub async fn delete_unmapped_track_file_at(
    connection: &mut PgConnection,
    path: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM track_files WHERE path = $1 AND album_id IS NULL",
        path
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The track file recorded at `path`, if any.
///
/// # Errors
/// The database's.
pub async fn track_file_at(
    connection: &mut PgConnection,
    path: &str,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!("SELECT id FROM track_files WHERE path = $1", path)
        .fetch_optional(connection)
        .await
}

/// The release holding `track_id`.
///
/// # Errors
/// The database's.
pub async fn release_of_track(pool: &PgPool, track_id: i32) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT album_release_id FROM tracks WHERE id = $1",
        track_id
    )
    .fetch_optional(pool)
    .await
}

/// A renamed file's new path, in the caller's transaction.
///
/// # Errors
/// The database's (a path another file holds among them).
pub async fn set_track_file_path(
    connection: &mut PgConnection,
    id: i32,
    path: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!("UPDATE track_files SET path = $2 WHERE id = $1", id, path)
        .execute(connection)
        .await?;
    Ok(())
}

/// What Kodi's `album.nfo` says of an album: its monitored release's ids
/// and labels, and the album's images.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumNfoFacts {
    pub title: String,
    pub foreign_album_id: String,
    pub foreign_release_id: String,
    pub release_date: Option<NaiveDate>,
    pub labels: Vec<String>,
    pub images: Value,
}

/// The album's facts; `None` without a monitored release.
///
/// # Errors
/// The database's.
pub async fn album_nfo_facts(
    executor: impl PgExecutor<'_>,
    album_id: i32,
) -> Result<Option<AlbumNfoFacts>, sqlx::Error> {
    sqlx::query_as!(
        AlbumNfoFacts,
        "SELECT a.title, a.foreign_album_id, r.foreign_release_id, a.release_date, r.labels,
                a.images
         FROM albums a JOIN album_releases r ON r.album_id = a.id AND r.monitored
         WHERE a.id = $1
         LIMIT 1",
        album_id,
    )
    .fetch_optional(executor)
    .await
}

/// A track of a track file, as the track `.xml`s write it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackNfoRow {
    pub track_file_id: i32,
    pub title: String,
    pub track_number: String,
    pub absolute_track_number: i32,
}

/// The tracks of these track files, by file and number.
///
/// # Errors
/// The database's.
pub async fn track_nfo_rows(
    executor: impl PgExecutor<'_>,
    track_file_ids: &[i32],
) -> Result<Vec<TrackNfoRow>, sqlx::Error> {
    sqlx::query_as!(
        TrackNfoRow,
        r#"SELECT track_file_id AS "track_file_id!", title, track_number, absolute_track_number
           FROM tracks WHERE track_file_id = ANY($1)
           ORDER BY track_file_id, medium_number, absolute_track_number, id"#,
        track_file_ids,
    )
    .fetch_all(executor)
    .await
}
