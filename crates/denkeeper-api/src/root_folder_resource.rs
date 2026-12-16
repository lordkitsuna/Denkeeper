//! [`RootFolderResource`]: `/api/v5/rootfolder`.

use serde::{Deserialize, Serialize};

/// Sonarr's `RootFolderResource` (v5). Space is `None` (left out) when the
/// folder couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RootFolderResource {
    pub id: i32,
    pub path: String,
    pub accessible: bool,
    pub is_empty: bool,
    /// Bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_space: Option<i64>,
    /// Bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_space: Option<i64>,
    pub unmapped_folders: Vec<UnmappedFolder>,
}

/// A folder in a root folder that no series uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnmappedFolder {
    pub name: String,
    pub path: String,
    /// Relative to the root folder.
    pub relative_path: String,
}

/// What `POST /api/v5/rootfolder` reads; other fields are ignored, as upstream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootFolderRequest {
    #[serde(default)]
    pub path: Option<String>,
}

impl UnmappedFolder {
    #[must_use]
    pub fn in_root(root: &str, name: &str) -> Self {
        let path = if root == "/" {
            format!("/{name}")
        } else {
            format!("{root}/{name}")
        };
        Self {
            name: name.to_owned(),
            path,
            relative_path: name.to_owned(),
        }
    }
}
