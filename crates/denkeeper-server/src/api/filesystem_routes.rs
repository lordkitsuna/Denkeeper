//! `/api/v5/diskspace` and `/api/v5/filesystem` (upstream's v5
//! `DiskSpaceController` and `FileSystemController`; D57): free space on
//! the disks, and folder browsing for path pickers.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path as FsPath;

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Utc};
use denkeeper_api::{
    DiskSpaceResource, FileSystemEntityType, FileSystemMediaFileResource, FileSystemModel,
    FileSystemResult, FileSystemTypeResource,
};
use denkeeper_db::library;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::disk;
use crate::import::media_files;

/// The disks: each root folder holding a series, then every other storage
/// mount, sorted by path ignoring case. A disk whose space can't be read
/// is left out, as upstream.
pub async fn disk_space(
    State(api): State<ApiState>,
) -> Result<Json<Vec<DiskSpaceResource>>, ApiError> {
    let roots = library::root_folders(&api.pool).await?;
    let series_paths = library::series_paths(&api.pool).await?;
    let used_roots: Vec<String> = roots
        .into_iter()
        .map(|root| root.path)
        .filter(|root| {
            series_paths
                .iter()
                .any(|path| disk::is_parent_path(root, path))
        })
        .collect();
    let disks = tokio::task::spawn_blocking(move || disks(&used_roots))
        .await
        .map_err(|error| ApiError::Internal(format!("disk space task failed: {error}")))?;
    Ok(Json(disks))
}

/// Blocking: [`disk_space`]'s listing. Upstream's root of a series' root
/// folder is `Path.GetPathRoot`, always `/` on Linux; the mount holding
/// the root folder is used instead, so a library on its own disk shows
/// even when that mount isn't otherwise listed.
fn disks(used_roots: &[String]) -> Vec<DiskSpaceResource> {
    let mounts = disk::mounts();
    let mut points = BTreeSet::new();
    for root in used_roots {
        if !disk::folder_exists(root) {
            continue;
        }
        let point = disk::mount_of(&mounts, root)
            .map_or_else(|| "/".to_owned(), |mount| mount.point.clone());
        points.insert(point);
    }
    for mount in mounts.iter().filter(|mount| disk::is_storage(mount)) {
        points.insert(mount.point.clone());
    }
    let mut disks: Vec<DiskSpaceResource> = points
        .into_iter()
        .filter_map(|point| {
            let (free_space, total_space) = disk::space(&point)?;
            let label = mounts
                .iter()
                .rev()
                .find(|mount| mount.point == point)
                .map(|mount| mount.source.clone());
            Some(DiskSpaceResource {
                id: 0,
                path: point,
                label,
                free_space,
                total_space,
            })
        })
        .collect();
    disks.sort_by_key(|disk| disk.path.to_lowercase());
    disks
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentsQuery {
    path: Option<String>,
    #[serde(default)]
    include_files: bool,
    #[serde(default)]
    allow_folders_without_trailing_slashes: bool,
}

/// A folder's subfolders (and files, when asked). Upstream's rule: the
/// query is cut back to its last `/`, so `/srv/tv` lists `/srv/`, unless
/// trailing slashes may be left off and `/srv/tv` is a folder.
pub async fn contents(
    Query(query): Query<ContentsQuery>,
) -> Result<Json<FileSystemResult>, ApiError> {
    let result = tokio::task::spawn_blocking(move || lookup_contents(&query))
        .await
        .map_err(|error| ApiError::Internal(format!("folder listing task failed: {error}")))?;
    Ok(Json(result))
}

fn lookup_contents(query: &ContentsQuery) -> FileSystemResult {
    let text = query
        .path
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        .unwrap_or("/");
    if query.allow_folders_without_trailing_slashes
        && disk::is_valid_path(text)
        && disk::folder_exists(text)
    {
        return listing(&with_slash(text), query.include_files);
    }
    match text.rfind('/') {
        Some(index) => listing(&text[..=index], query.include_files),
        None => FileSystemResult::default(),
    }
}

/// `folder` ends with `/`.
fn listing(folder: &str, include_files: bool) -> FileSystemResult {
    let parent = parent(folder);
    let Ok(entries) = fs::read_dir(folder) else {
        return FileSystemResult {
            parent,
            ..FileSystemResult::default()
        };
    };
    let mut directories = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Symlinks count as what they point to, as .NET's listings do.
        let Ok(metadata) = fs::metadata(entry.path()) else {
            continue;
        };
        let last_modified = metadata.modified().ok().map(DateTime::<Utc>::from);
        let path = format!("{folder}{name}");
        if metadata.is_dir() {
            if !disk::is_special_folder(&name) {
                directories.push(FileSystemModel {
                    kind: FileSystemEntityType::Folder,
                    path: with_slash(&path),
                    name,
                    extension: None,
                    size: 0,
                    last_modified,
                });
            }
        } else if include_files {
            files.push(FileSystemModel {
                kind: FileSystemEntityType::File,
                extension: Some(extension(&name)),
                size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
                path,
                name,
                last_modified,
            });
        }
    }
    // .NET's default string order ignores case first.
    directories.sort_by(|a, b| sort_key(&a.name).cmp(&sort_key(&b.name)));
    files.sort_by(|a, b| sort_key(&a.name).cmp(&sort_key(&b.name)));
    FileSystemResult {
        parent,
        directories,
        files,
    }
}

fn sort_key(name: &str) -> (String, &str) {
    (name.to_lowercase(), name)
}

fn with_slash(path: &str) -> String {
    if path.ends_with('/') {
        path.to_owned()
    } else {
        format!("{path}/")
    }
}

/// .NET's `FileInfo.Extension`: from the last dot, '' when there is none
/// (a leading dot alone, as in `.hidden`, counts as one).
fn extension(name: &str) -> String {
    name.rfind('.')
        .map_or_else(String::new, |index| name[index..].to_owned())
}

/// The folder above `folder`, with a trailing slash; `None` for `/`.
fn parent(folder: &str) -> Option<String> {
    let trimmed = folder.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let parent = FsPath::new(trimmed).parent()?.to_str()?;
    Some(with_slash(parent))
}

#[derive(Debug, Deserialize)]
pub struct PathQuery {
    #[serde(default)]
    path: String,
}

/// `file` when a file is there; otherwise `folder`, even when nothing is,
/// so the answer says nothing about the disk (upstream's rule).
pub async fn entity_type(Query(query): Query<PathQuery>) -> Json<FileSystemTypeResource> {
    let is_file = tokio::task::spawn_blocking(move || {
        fs::metadata(&query.path).is_ok_and(|meta| meta.is_file())
    })
    .await
    .unwrap_or(false);
    Json(FileSystemTypeResource {
        kind: if is_file {
            FileSystemEntityType::File
        } else {
            FileSystemEntityType::Folder
        },
    })
}

/// Lidarr's `GET /api/v1/filesystem/mediafiles`: the audio files under
/// a folder, at any depth, as `{path, name}` (D177); none when it isn't
/// a folder. The disk scan's skipped folders and files are left out
/// here too.
pub async fn audio_files(Query(query): Query<PathQuery>) -> Result<Json<Value>, ApiError> {
    let files = tokio::task::spawn_blocking(move || {
        if !disk::folder_exists(&query.path) {
            return Vec::new();
        }
        media_files::list_audio_files(FsPath::new(&query.path))
            .unwrap_or_else(|error| {
                tracing::warn!(path = %query.path, %error, "folder unreadable");
                Vec::new()
            })
            .into_iter()
            .map(|file| {
                json!({
                    "path": file.path.to_string_lossy(),
                    "name": file.path.file_name().map(|name| name.to_string_lossy().into_owned()),
                })
            })
            .collect()
    })
    .await
    .map_err(|error| ApiError::Internal(format!("media file task failed: {error}")))?;
    Ok(Json(Value::Array(files)))
}

/// The video files under a folder, at any depth; none when it isn't a
/// folder.
pub async fn media_files(
    Query(query): Query<PathQuery>,
) -> Result<Json<Vec<FileSystemMediaFileResource>>, ApiError> {
    let files = tokio::task::spawn_blocking(move || {
        if !disk::folder_exists(&query.path) {
            return Vec::new();
        }
        media_files::list_video_files(FsPath::new(&query.path))
            .unwrap_or_else(|error| {
                tracing::warn!(path = %query.path, %error, "folder unreadable");
                Vec::new()
            })
            .into_iter()
            .map(|file| FileSystemMediaFileResource {
                name: file
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: file.path.to_string_lossy().into_owned(),
                relative_path: file.relative_path,
            })
            .collect()
    })
    .await
    .map_err(|error| ApiError::Internal(format!("media file task failed: {error}")))?;
    Ok(Json(files))
}
