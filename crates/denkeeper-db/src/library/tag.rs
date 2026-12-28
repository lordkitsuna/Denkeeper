//! Tags: labels that link series, indexers and download clients
//! (upstream's `Tags`). Labels compare without letter case.

use sqlx::{PgConnection, PgPool};

use crate::constraint;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub id: i32,
    pub label: String,
}

/// Every tag, by id.
pub async fn tags(pool: &PgPool) -> Result<Vec<Tag>, sqlx::Error> {
    sqlx::query_as!(Tag, "SELECT id, label FROM tags ORDER BY id")
        .fetch_all(pool)
        .await
}

/// The tag with this label (any letter case), created if there is none.
pub async fn ensure_tag(connection: &mut PgConnection, label: &str) -> Result<i32, sqlx::Error> {
    if let Some(id) =
        sqlx::query_scalar!("SELECT id FROM tags WHERE lower(label) = lower($1)", label)
            .fetch_optional(&mut *connection)
            .await?
    {
        return Ok(id);
    }
    sqlx::query_scalar!("INSERT INTO tags (label) VALUES ($1) RETURNING id", label)
        .fetch_one(connection)
        .await
}

/// One tag.
pub async fn tag(pool: &PgPool, id: i32) -> Result<Option<Tag>, sqlx::Error> {
    sqlx::query_as!(Tag, "SELECT id, label FROM tags WHERE id = $1", id)
        .fetch_optional(pool)
        .await
}

/// Upstream's `TagService.Add`: a label that exists (any case) gives that
/// tag; a new one is stored lower case.
pub async fn add_tag(pool: &PgPool, label: &str) -> Result<i32, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    ensure_tag(&mut connection, &label.to_lowercase()).await
}

/// Why a tag can't be renamed or deleted.
#[derive(Debug, thiserror::Error)]
pub enum TagChangeError {
    #[error("A tag labelled '{0}' already exists")]
    LabelTaken(String),
    #[error("'{0}' cannot be deleted since it's still in use")]
    InUse(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Renames a tag (lower case); `false` if there is none.
pub async fn rename_tag(pool: &PgPool, id: i32, label: &str) -> Result<bool, TagChangeError> {
    let label = label.to_lowercase();
    match sqlx::query!("UPDATE tags SET label = $2 WHERE id = $1", id, label)
        .execute(pool)
        .await
    {
        Ok(done) => Ok(done.rows_affected() > 0),
        Err(error) if constraint::violates(&error, constraint::TAG_LABEL) => {
            Err(TagChangeError::LabelTaken(label))
        }
        Err(error) => Err(error.into()),
    }
}

/// What uses a tag (upstream's `TagDetails`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagUsage {
    pub id: i32,
    pub label: String,
    pub delay_profile_ids: Vec<i32>,
    /// Release profiles for the tag (upstream's `RestrictionIds`).
    pub release_profile_ids: Vec<i32>,
    /// Release profiles that exclude it.
    pub excluded_release_profile_ids: Vec<i32>,
    pub connection_ids: Vec<i32>,
    pub import_list_ids: Vec<i32>,
    pub indexer_ids: Vec<i32>,
    pub download_client_ids: Vec<i32>,
    pub series_ids: Vec<i32>,
    /// Movies with the tag (D98): tags are shared by both libraries.
    pub movie_ids: Vec<i32>,
    /// The movies' delay and release profiles (D105).
    pub movie_delay_profile_ids: Vec<i32>,
    pub movie_release_profile_ids: Vec<i32>,
    /// The movies' import lists (D160).
    pub movie_import_list_ids: Vec<i32>,
    /// Auto tagging rules that give the tag (D122).
    pub auto_tag_ids: Vec<i32>,
    /// Artists with the tag (D177).
    pub artist_ids: Vec<i32>,
    /// Lidarr's delay and release profiles with the tag (D177).
    pub music_delay_profile_ids: Vec<i32>,
    pub music_release_profile_ids: Vec<i32>,
    /// Lidarr's import lists with the tag (D177).
    pub music_import_list_ids: Vec<i32>,
    /// Music root folders giving the tag by default: Lidarr's `TagDetails`
    /// counts them as a use, though its resource doesn't list them.
    pub music_root_folder_ids: Vec<i32>,
}

impl TagUsage {
    #[must_use]
    pub fn in_use(&self) -> bool {
        !(self.delay_profile_ids.is_empty()
            && self.release_profile_ids.is_empty()
            && self.excluded_release_profile_ids.is_empty()
            && self.connection_ids.is_empty()
            && self.import_list_ids.is_empty()
            && self.indexer_ids.is_empty()
            && self.download_client_ids.is_empty()
            && self.series_ids.is_empty()
            && self.movie_ids.is_empty()
            && self.movie_delay_profile_ids.is_empty()
            && self.movie_release_profile_ids.is_empty()
            && self.movie_import_list_ids.is_empty()
            && self.auto_tag_ids.is_empty()
            && self.artist_ids.is_empty()
            && self.music_delay_profile_ids.is_empty()
            && self.music_release_profile_ids.is_empty()
            && self.music_import_list_ids.is_empty()
            && self.music_root_folder_ids.is_empty())
    }
}

/// Every tag with what uses it, by id.
pub async fn tag_usage(pool: &PgPool) -> Result<Vec<TagUsage>, sqlx::Error> {
    sqlx::query_as!(
        TagUsage,
        r#"
        SELECT t.id, t.label,
               array(SELECT delay_profile_id FROM delay_profile_tags x WHERE x.tag_id = t.id
                     ORDER BY 1) AS "delay_profile_ids!",
               array(SELECT release_profile_id FROM release_profile_tags x
                     WHERE x.tag_id = t.id AND NOT x.excluded ORDER BY 1)
                 AS "release_profile_ids!",
               array(SELECT release_profile_id FROM release_profile_tags x
                     WHERE x.tag_id = t.id AND x.excluded ORDER BY 1)
                 AS "excluded_release_profile_ids!",
               array(SELECT connection_id FROM connection_tags x WHERE x.tag_id = t.id
                     ORDER BY 1) AS "connection_ids!",
               array(SELECT import_list_id FROM import_list_tags x WHERE x.tag_id = t.id
                     ORDER BY 1) AS "import_list_ids!",
               array(SELECT indexer_id FROM indexer_tags x WHERE x.tag_id = t.id
                     ORDER BY 1) AS "indexer_ids!",
               array(SELECT download_client_id FROM download_client_tags x WHERE x.tag_id = t.id
                     ORDER BY 1) AS "download_client_ids!",
               array(SELECT series_id FROM series_tags x WHERE x.tag_id = t.id
                     ORDER BY 1) AS "series_ids!",
               array(SELECT movie_id FROM movie_tags x WHERE x.tag_id = t.id
                     ORDER BY 1) AS "movie_ids!",
               array(SELECT delay_profile_id FROM movie_delay_profile_tags x
                     WHERE x.tag_id = t.id ORDER BY 1) AS "movie_delay_profile_ids!",
               array(SELECT release_profile_id FROM movie_release_profile_tags x
                     WHERE x.tag_id = t.id ORDER BY 1) AS "movie_release_profile_ids!",
               array(SELECT import_list_id FROM movie_import_list_tags x
                     WHERE x.tag_id = t.id ORDER BY 1) AS "movie_import_list_ids!",
               array(SELECT auto_tag_id FROM auto_tag_tags x WHERE x.tag_id = t.id
                     ORDER BY 1) AS "auto_tag_ids!",
               array(SELECT artist_id FROM artist_tags x WHERE x.tag_id = t.id
                     ORDER BY 1) AS "artist_ids!",
               array(SELECT delay_profile_id FROM music_delay_profile_tags x
                     WHERE x.tag_id = t.id ORDER BY 1) AS "music_delay_profile_ids!",
               array(SELECT release_profile_id FROM music_release_profile_tags x
                     WHERE x.tag_id = t.id ORDER BY 1) AS "music_release_profile_ids!",
               array(SELECT import_list_id FROM music_import_list_tags x
                     WHERE x.tag_id = t.id ORDER BY 1) AS "music_import_list_ids!",
               array(SELECT root_folder_id FROM music_root_folder_tags x
                     WHERE x.tag_id = t.id ORDER BY 1) AS "music_root_folder_ids!"
        FROM tags t ORDER BY t.id
        "#
    )
    .fetch_all(pool)
    .await
}

/// Upstream's `TagService.Delete`: refused while anything uses the tag.
/// True when it existed.
///
/// Also refused while the clean library tags with it (`keepAndTag`), our
/// own guard: upstream's details don't count `ListSyncTag`, and here the
/// column's `ON DELETE SET NULL` would quietly stop the tagging. The
/// settings row is locked, so a save of the settings can't slip between.
pub async fn delete_tag(pool: &PgPool, id: i32) -> Result<bool, TagChangeError> {
    let Some(usage) = tag_usage(pool)
        .await?
        .into_iter()
        .find(|usage| usage.id == id)
    else {
        return Ok(false);
    };
    if usage.in_use() {
        return Err(TagChangeError::InUse(usage.label));
    }
    let mut transaction = pool.begin().await?;
    let list_sync = sqlx::query!(
        "SELECT list_sync_level, list_sync_tag FROM import_list_config WHERE id = 1 FOR UPDATE"
    )
    .fetch_optional(&mut *transaction)
    .await?;
    if list_sync
        .is_some_and(|row| row.list_sync_level == "keepAndTag" && row.list_sync_tag == Some(id))
    {
        return Err(TagChangeError::InUse(usage.label));
    }
    match sqlx::query!("DELETE FROM tags WHERE id = $1", id)
        .execute(&mut *transaction)
        .await
    {
        Ok(_) => {
            transaction.commit().await?;
            Ok(true)
        }
        // Something took it meanwhile.
        Err(sqlx::Error::Database(error)) if error.is_foreign_key_violation() => {
            Err(TagChangeError::InUse(usage.label))
        }
        Err(error) => Err(error.into()),
    }
}
