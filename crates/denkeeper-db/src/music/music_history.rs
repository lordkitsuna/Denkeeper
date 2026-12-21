//! The music's history (Lidarr's `EntityHistory`; D177): one row per
//! event and album, with Lidarr's quality ids.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

/// A stored history row.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicHistoryRow {
    pub id: i32,
    pub artist_id: i32,
    /// `None` for events of the whole artist.
    pub album_id: Option<i32>,
    pub track_id: Option<i32>,
    /// Lidarr's `EntityHistoryEventType` in camelCase.
    pub event_type: String,
    pub date: DateTime<Utc>,
    /// Lidarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub source_title: String,
    pub download_id: Option<String>,
    /// A JSON object of strings.
    pub data: Value,
}

/// A history row to write.
#[derive(Debug, Clone)]
pub struct NewMusicHistory {
    pub artist_id: i32,
    pub album_id: Option<i32>,
    pub track_id: Option<i32>,
    /// Lidarr's `EntityHistoryEventType` in camelCase (`grabbed`, ...).
    pub event_type: &'static str,
    /// Lidarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub source_title: String,
    pub download_id: Option<String>,
    /// A JSON object of strings, camelCase keys.
    pub data: Value,
}

impl NewMusicHistory {
    /// Writes the row in the caller's transaction.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<i32, sqlx::Error> {
        sqlx::query_scalar!(
            r#"
            INSERT INTO music_history (artist_id, album_id, track_id, event_type, quality_id,
                                       revision_version, revision_real, revision_is_repack,
                                       source_title, download_id, data)
            VALUES ($1, $2, $3, $4::text::music_history_event, $5, $6, $7, $8, $9, $10, $11)
            RETURNING id
            "#,
            self.artist_id,
            self.album_id,
            self.track_id,
            self.event_type,
            self.quality_id,
            self.revision_version,
            self.revision_real,
            self.revision_is_repack,
            self.source_title,
            self.download_id.as_deref().filter(|id| !id.is_empty()),
            self.data,
        )
        .fetch_one(connection)
        .await
    }
}

/// One artist's rows, newest first (Lidarr's `GetByArtist`); an album's
/// first row is its `MostRecentForAlbum`.
pub async fn music_history_of(
    pool: &PgPool,
    artist_id: i32,
    event_type: Option<&str>,
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT id, artist_id, album_id, track_id, event_type::text AS "event_type!", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE artist_id = $1 AND ($2::text IS NULL OR event_type::text = $2)
        ORDER BY date DESC, id DESC
        "#,
        artist_id,
        event_type,
    )
    .fetch_all(pool)
    .await
}
