//! Loads what music matching and release decisions read (D177): every
//! artist's identity, an artist's albums with their releases' dates and
//! lengths, and the artist's own row.

use chrono::{DateTime, NaiveDate, Utc};
use denkeeper_matching::find_music::{MusicAlbumIdentity, MusicArtistIdentity, MusicReleaseDate};
use sqlx::PgPool;

/// An album with the lengths Lidarr's size checks read.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumMatchRow {
    pub identity: MusicAlbumIdentity,
    pub disambiguation: String,
    /// The shortest and longest of its releases that count (monitored
    /// ones, or any when any release will do), in milliseconds; 0 when
    /// none does.
    pub durations: (i64, i64),
    /// A local album (D198): searches and release decisions leave it out.
    pub local: bool,
}

/// What judging an artist's releases reads of its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistJudgeRow {
    pub id: i32,
    pub name: String,
    pub path: String,
    pub monitored: bool,
    pub quality_profile_id: i32,
    /// Sorted.
    pub tags: Vec<i32>,
    /// A local artist (D198): nothing of it is searched for.
    pub local: bool,
}

/// Every artist as matching recognizes it, in one query.
///
/// # Errors
/// The database's.
pub async fn music_artist_identities(
    pool: &PgPool,
) -> Result<Vec<MusicArtistIdentity>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT a.id, m.name, a.clean_name, m.aliases, a.monitored
        FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
        ORDER BY a.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            MusicArtistIdentity::new(row.id, row.name, row.clean_name, row.aliases, row.monitored)
        })
        .collect())
}

/// `artist_id`'s row; `None` when there is no such artist.
///
/// # Errors
/// The database's.
pub async fn artist_judge_row(
    pool: &PgPool,
    artist_id: i32,
) -> Result<Option<ArtistJudgeRow>, sqlx::Error> {
    sqlx::query_as!(
        ArtistJudgeRow,
        r#"
        SELECT a.id, m.name, a.path, a.monitored, a.quality_profile_id,
               array(SELECT t.tag_id FROM artist_tags t
                     WHERE t.artist_id = a.id ORDER BY t.tag_id) AS "tags!",
               m.local
        FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
        WHERE a.id = $1
        "#,
        artist_id
    )
    .fetch_optional(pool)
    .await
}

/// `artist_id`'s albums (by id) as matching and the size checks read
/// them.
///
/// # Errors
/// The database's.
pub async fn artist_album_matches(
    pool: &PgPool,
    artist_id: i32,
) -> Result<Vec<AlbumMatchRow>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT al.id, al.title, al.clean_title, al.disambiguation, al.release_date,
               al.monitored, al.any_release_ok, al.secondary_types, al.local,
               array(SELECT r.release_date FROM album_releases r
                     WHERE r.album_id = al.id ORDER BY r.id)
                   AS "release_dates!: Vec<Option<NaiveDate>>",
               array(SELECT r.monitored FROM album_releases r
                     WHERE r.album_id = al.id ORDER BY r.id) AS "release_monitored!",
               COALESCE((SELECT min(r.duration) FROM album_releases r
                         WHERE r.album_id = al.id AND (r.monitored OR al.any_release_ok)), 0)
                   AS "shortest!",
               COALESCE((SELECT max(r.duration) FROM album_releases r
                         WHERE r.album_id = al.id AND (r.monitored OR al.any_release_ok)), 0)
                   AS "longest!"
        FROM albums al
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE a.id = $1
        ORDER BY al.id
        "#,
        artist_id
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| AlbumMatchRow {
            identity: MusicAlbumIdentity {
                id: row.id,
                title: row.title,
                clean_title: row.clean_title,
                release_date: row.release_date,
                monitored: row.monitored,
                any_release_ok: row.any_release_ok,
                secondary_types: row.secondary_types,
                releases: row
                    .release_dates
                    .into_iter()
                    .zip(row.release_monitored)
                    .map(|(release_date, monitored)| MusicReleaseDate {
                        release_date,
                        monitored,
                    })
                    .collect(),
            },
            disambiguation: row.disambiguation,
            durations: (row.shortest, row.longest),
            local: row.local,
        })
        .collect())
}

/// The library artist `album_id` belongs to; `None` when there is no such
/// album.
///
/// # Errors
/// The database's.
pub async fn album_artist(pool: &PgPool, album_id: i32) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT a.id FROM albums al
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE al.id = $1
        "#,
        album_id
    )
    .fetch_optional(pool)
    .await
}

/// Whether `album_id` is a local album (D198); false when there's no
/// such album.
///
/// # Errors
/// The database's.
pub async fn is_local_album(pool: &PgPool, album_id: i32) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query_scalar!("SELECT local FROM albums WHERE id = $1", album_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or(false),
    )
}

/// An album Lidarr's `MissingAlbumSearchCommand` searches for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingAlbum {
    pub id: i32,
    pub artist_id: i32,
    pub last_search_time: Option<DateTime<Utc>>,
}

/// Lidarr's `AlbumsWithoutFiles` as its missing search filters it: the
/// monitored albums of monitored artists (one artist's, when given),
/// released by `today`, whose monitored release has a track without a
/// file; by id. Local albums (D198) are never searched for.
///
/// # Errors
/// The database's.
pub async fn missing_albums(
    pool: &PgPool,
    artist_id: Option<i32>,
    today: NaiveDate,
) -> Result<Vec<MissingAlbum>, sqlx::Error> {
    sqlx::query_as!(
        MissingAlbum,
        r#"
        SELECT al.id, a.id AS "artist_id!", al.last_search_time
        FROM albums al
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE al.monitored AND a.monitored AND NOT al.local
          AND al.release_date <= $1
          AND ($2::integer IS NULL OR a.id = $2)
          AND EXISTS (
              SELECT 1 FROM album_releases r
              JOIN tracks t ON t.album_release_id = r.id
              WHERE r.album_id = al.id AND r.monitored AND t.track_file_id IS NULL
          )
        ORDER BY al.id
        "#,
        today,
        artist_id
    )
    .fetch_all(pool)
    .await
}

/// An album on Lidarr's Wanted lists, with what their sort keys read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WantedAlbum {
    pub id: i32,
    pub artist_id: i32,
    pub artist_sort_name: String,
    pub title: String,
    pub album_type: String,
    pub release_date: Option<NaiveDate>,
    pub last_search_time: Option<DateTime<Utc>>,
}

/// Lidarr's `AlbumsWithoutFiles` with the Wanted filter: albums released
/// by `today` whose monitored release has a track without a file; the
/// monitored ones of monitored artists, or with `monitored` false every
/// other; by id. Local albums (D198) aren't wanted: nothing can fetch
/// them.
///
/// # Errors
/// The database's.
pub async fn wanted_missing_albums(
    pool: &PgPool,
    monitored: bool,
    today: NaiveDate,
) -> Result<Vec<WantedAlbum>, sqlx::Error> {
    sqlx::query_as!(
        WantedAlbum,
        r#"
        SELECT al.id, a.id AS "artist_id!", a.sort_name AS artist_sort_name, al.title,
               al.album_type, al.release_date, al.last_search_time
        FROM albums al
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE (al.monitored AND a.monitored) = $1 AND NOT al.local
          AND al.release_date <= $2
          AND EXISTS (
              SELECT 1 FROM album_releases r
              JOIN tracks t ON t.album_release_id = r.id
              WHERE r.album_id = al.id AND r.monitored AND t.track_file_id IS NULL
          )
        ORDER BY al.id
        "#,
        monitored,
        today
    )
    .fetch_all(pool)
    .await
}

/// Lidarr's `AlbumsWhereCutoffUnmet` with the Wanted filter: albums whose
/// monitored release has a track file of a quality below its artist's
/// profile's cutoff, `(profile id, quality id)` pairs given side by
/// side; monitored as [`wanted_missing_albums`]; by id. Local albums
/// (D198) are left out: there's nothing to upgrade them from.
///
/// # Errors
/// The database's.
pub async fn cutoff_unmet_albums(
    pool: &PgPool,
    monitored: bool,
    profile_ids: &[i32],
    quality_ids: &[i32],
) -> Result<Vec<WantedAlbum>, sqlx::Error> {
    sqlx::query_as!(
        WantedAlbum,
        r#"
        SELECT al.id, a.id AS "artist_id!", a.sort_name AS artist_sort_name, al.title,
               al.album_type, al.release_date, al.last_search_time
        FROM albums al
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE (al.monitored AND a.monitored) = $1 AND NOT al.local
          AND EXISTS (
              SELECT 1 FROM album_releases r
              JOIN tracks t ON t.album_release_id = r.id
              JOIN track_files f ON f.id = t.track_file_id
              JOIN unnest($2::int4[], $3::int4[]) AS below (profile_id, quality_id)
                ON below.profile_id = a.quality_profile_id AND below.quality_id = f.quality_id
              WHERE r.album_id = al.id AND r.monitored
          )
        ORDER BY al.id
        "#,
        monitored,
        profile_ids,
        quality_ids
    )
    .fetch_all(pool)
    .await
}
