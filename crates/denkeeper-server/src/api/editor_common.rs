//! What the series, movie and artist editors share (upstream's
//! `SeriesEditorController`, Radarr's `MovieEditorController`, Lidarr's
//! `ArtistEditorController`): `applyTags`, the root folder and tag checks,
//! and a folder put under a new root folder.

use std::path::Path as FilePath;

use denkeeper_api::ValidationFailure;
use denkeeper_db::library;
use denkeeper_db::music;
use denkeeper_db::sqlx::PgPool;
use denkeeper_profiles::Library;
use serde_json::json;

use crate::api::api_error::ApiError;
use crate::disk;

/// Upstream's `ApplyTags`: how an editor's `tags` change an item's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApplyTags {
    Add,
    Remove,
    Replace,
}

impl ApplyTags {
    /// `applyTags` as the binder reads it: case ignored, `add` when absent
    /// or empty; 400 for anything else.
    pub(crate) fn parse(text: Option<&str>) -> Result<Self, ApiError> {
        match text.map(str::trim) {
            None | Some("") => Ok(Self::Add),
            Some(text) if text.eq_ignore_ascii_case("add") => Ok(Self::Add),
            Some(text) if text.eq_ignore_ascii_case("remove") => Ok(Self::Remove),
            Some(text) if text.eq_ignore_ascii_case("replace") => Ok(Self::Replace),
            Some(text) => Err(ApiError::BadRequest(format!("Invalid applyTags: {text}"))),
        }
    }

    /// An item's tags after the request's `tags`, sorted, each once.
    pub(crate) fn apply(self, current: &[i32], tags: &[i32]) -> Vec<i32> {
        let mut new: Vec<i32> = match self {
            Self::Add => current.iter().chain(tags).copied().collect(),
            Self::Remove => current
                .iter()
                .copied()
                .filter(|tag| !tags.contains(tag))
                .collect(),
            Self::Replace => tags.to_vec(),
        };
        new.sort_unstable();
        new.dedup();
        new
    }
}

/// The request's `rootFolderPath`, unless absent or blank (then the items
/// keep their folders).
pub(crate) fn requested_root(text: Option<&str>) -> Option<&str> {
    text.filter(|root| !root.trim().is_empty())
}

/// The editors' `RootFolderPath` rules: a valid path (`PathValidator`) of
/// one of `media`'s root folders (`RootFolderExistsValidator`). The root
/// folders are read only for a valid path. Music's stored root folders are
/// compared cleaned, the others as stored.
pub(crate) async fn root_folder_failure(
    pool: &PgPool,
    media: Library,
    root: &str,
) -> Result<Option<ValidationFailure>, ApiError> {
    if !disk::is_valid_path(root) {
        return Ok(Some(ValidationFailure::rule(
            "RootFolderPath",
            "PathValidator",
            format!("Invalid Path: '{root}'"),
            json!(root),
        )));
    }
    let clean = disk::clean_path(root);
    let known = match media {
        Library::Series => library::root_folders(pool)
            .await?
            .iter()
            .any(|folder| folder.path == clean),
        Library::Movies => library::movie_root_folders(pool)
            .await?
            .iter()
            .any(|folder| folder.path == clean),
        Library::Music => music::music_root_folders(pool)
            .await?
            .iter()
            .any(|folder| disk::clean_path(&folder.path) == clean),
    };
    if known {
        Ok(None)
    } else {
        Ok(Some(ValidationFailure::rule(
            "RootFolderPath",
            "RootFolderExistsValidator",
            format!("Root folder '{root}' does not exist"),
            json!(root),
        )))
    }
}

/// `TagExistsValidator` for the ids among `tags` that name no tag. The
/// upstreams don't check this; here a missing tag would fail the foreign
/// key.
pub(crate) async fn tags_failure(
    pool: &PgPool,
    tags: &[i32],
) -> Result<Option<ValidationFailure>, ApiError> {
    let missing = library::missing_tags(pool, tags).await?;
    if missing.is_empty() {
        return Ok(None);
    }
    let list: Vec<String> = missing.iter().map(ToString::to_string).collect();
    Ok(Some(ValidationFailure::rule(
        "Tags",
        "TagExistsValidator",
        format!("Tag {} does not exist", list.join(", ")),
        json!(tags),
    )))
}

/// `folder` under `root`, cleaned.
pub(crate) fn under_root(root: &str, folder: &str) -> String {
    disk::clean_path(&FilePath::new(root).join(folder).to_string_lossy())
}

/// `stored`'s folder name kept under a new `root` (Radarr's and Lidarr's
/// `useExistingRelativeFolder`), cleaned; an empty name when `stored` has
/// none.
pub(crate) fn rehome(root: &str, stored: &str) -> String {
    let name = FilePath::new(stored)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    under_root(root, &name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_added_removed_or_replaced() {
        assert_eq!(ApplyTags::Add.apply(&[3, 1], &[2, 1]), [1, 2, 3]);
        assert_eq!(ApplyTags::Remove.apply(&[3, 1], &[1]), [3]);
        assert_eq!(ApplyTags::Replace.apply(&[3, 1], &[5]), [5]);
        assert_eq!(ApplyTags::parse(None).unwrap(), ApplyTags::Add);
        assert_eq!(
            ApplyTags::parse(Some("REPLACE")).unwrap(),
            ApplyTags::Replace
        );
        assert!(
            ApplyTags::parse(Some("merge")).is_err(),
            "merge is no way to apply tags"
        );
    }
}
