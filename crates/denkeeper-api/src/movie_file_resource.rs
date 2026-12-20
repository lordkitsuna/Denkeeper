//! Radarr's movie file resources (`MovieFileResource`,
//! `MovieFileListResource`) and naming settings (`NamingConfigResource`,
//! `NamingExampleResource`; D141).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A movie file as Radarr shows it; nulls are left out, as Radarr's
/// serializer leaves them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieFileResource {
    pub id: i32,
    pub movie_id: i32,
    pub relative_path: String,
    pub path: String,
    /// Bytes.
    pub size: i64,
    pub date_added: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
    pub languages: Vec<Value>,
    pub quality: Value,
    /// `{id, name}` each.
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
    pub indexer_flags: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_info: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_file_path: Option<String>,
    pub quality_cutoff_not_met: bool,
}

/// A `PUT /api/v3/moviefile` body, or one entry of a bulk `PUT`; anything
/// `None` stays as stored.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovieFileRequest {
    pub id: i32,
    pub quality: Option<Value>,
    pub languages: Option<Vec<Value>>,
    pub indexer_flags: Option<i32>,
    pub edition: Option<String>,
    pub release_group: Option<String>,
    pub scene_name: Option<String>,
}

/// `PUT /api/v3/moviefile/editor`'s and `DELETE /api/v3/moviefile/bulk`'s
/// body.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovieFileListResource {
    pub movie_file_ids: Vec<i32>,
    pub languages: Option<Vec<Value>>,
    pub quality: Option<Value>,
    pub edition: Option<String>,
    pub release_group: Option<String>,
    pub scene_name: Option<String>,
    pub indexer_flags: Option<i32>,
}

/// Radarr's naming settings; `colonReplacementFormat` is its enum's name
/// (`smart`). Reading, it is a name or a number.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovieNamingConfigResource {
    pub id: i32,
    pub rename_movies: bool,
    pub replace_illegal_characters: bool,
    pub colon_replacement_format: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub standard_movie_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_folder_format: Option<String>,
}

/// Example names; `None` (left out) for an empty format.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieNamingExampleResource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_example: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_folder_example: Option<String>,
}

/// Radarr's `RenameMovieResource`: a file whose name would change. Its
/// `id` is Radarr's unset `RestResource` id, 0.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameMovieResource {
    pub id: i32,
    pub movie_id: i32,
    pub movie_file_id: i32,
    pub existing_path: String,
    pub new_path: String,
}

/// Radarr's `ExtraFileResource`: a movie's subtitle, metadata or other
/// extra file. `languageTags` and `title` are a subtitle's only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieExtraFileResource {
    pub id: i32,
    pub movie_id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_file_id: Option<i32>,
    pub relative_path: String,
    pub extension: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `subtitle`, `metadata` or `other`.
    #[serde(rename = "type")]
    pub kind: String,
}
