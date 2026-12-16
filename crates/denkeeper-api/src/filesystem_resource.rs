//! Upstream's v5 disk space and file system browsing resources.

use chrono::{DateTime, Utc};
use serde::Serialize;

/// One disk: upstream's `DiskSpaceResource`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskSpaceResource {
    pub id: i32,
    pub path: String,
    pub label: Option<String>,
    pub free_space: i64,
    pub total_space: i64,
}

/// Upstream's `FileSystemEntityType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FileSystemEntityType {
    Parent,
    Drive,
    Folder,
    File,
}

/// A folder or file in a listing: upstream's `FileSystemModel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSystemModel {
    #[serde(rename = "type")]
    pub kind: FileSystemEntityType,
    pub name: String,
    pub path: String,
    /// With the dot, '' when the file has none; `None` for folders.
    pub extension: Option<String>,
    pub size: i64,
    pub last_modified: Option<DateTime<Utc>>,
}

/// A folder's contents: upstream's `FileSystemResult`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSystemResult {
    /// With a trailing slash; `None` at the top.
    pub parent: Option<String>,
    pub directories: Vec<FileSystemModel>,
    pub files: Vec<FileSystemModel>,
}

/// Upstream's `FileSystemTypeResource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FileSystemTypeResource {
    #[serde(rename = "type")]
    pub kind: FileSystemEntityType,
}

/// A video file under a folder: upstream's `FileSystemMediaFileResource`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSystemMediaFileResource {
    pub path: String,
    pub relative_path: String,
    pub name: String,
}
