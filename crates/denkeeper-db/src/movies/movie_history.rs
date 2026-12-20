//! The movies' history (Radarr's `MovieHistory`; D135): one row per event,
//! with Radarr's quality and language ids.

use serde_json::Value;
use sqlx::PgConnection;

/// A history row to write.
#[derive(Debug, Clone)]
pub struct NewMovieHistory {
    pub movie_id: i32,
    /// Radarr's `MovieHistoryEventType` in camelCase (`grabbed`, ...).
    pub event_type: &'static str,
    /// Radarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub source_title: String,
    pub download_id: Option<String>,
    /// Radarr's language ids.
    pub languages: Vec<i32>,
    /// A JSON object of strings, camelCase keys.
    pub data: Value,
}

impl NewMovieHistory {
    /// Writes the row in the caller's transaction.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<i32, sqlx::Error> {
        sqlx::query_scalar!(
            r#"
            INSERT INTO movie_history (movie_id, event_type, quality_id, revision_version,
                                       revision_real, revision_is_repack, source_title,
                                       download_id, languages, data)
            VALUES ($1, $2::text::movie_history_event, $3, $4, $5, $6, $7, $8, $9, $10)
            RETURNING id
            "#,
            self.movie_id,
            self.event_type,
            self.quality_id,
            self.revision_version,
            self.revision_real,
            self.revision_is_repack,
            self.source_title,
            self.download_id.as_deref().filter(|id| !id.is_empty()),
            &self.languages,
            self.data,
        )
        .fetch_one(connection)
        .await
    }
}
