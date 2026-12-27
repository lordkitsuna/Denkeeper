//! Upstream's `ScanWatchFolder`: a blackhole's watch folder as download
//! items. A folder or video file is complete once nothing in it changed
//! for the grace period.
// Ported from Sonarr's ScanWatchFolder.cs (Copyright (c) Team Sonarr, GPLv3).

use std::collections::HashMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha1::{Digest, Sha1};

use crate::DownloadItemStatus;

/// Upstream's `SpecialFolders`.
const SPECIAL_FOLDERS: &[&str] = &[
    "boot",
    "bootmgr",
    "cache",
    "msocache",
    "recovery",
    "$recycle.bin",
    "recycler",
    "system volume information",
    "temporary internet files",
    "windows",
    ".fseventd",
    ".spotlight",
    ".trashes",
    ".vol",
    "cachedmessages",
    "caches",
    "trash",
    ".@__thumb",
    "@eadir",
    "#recycle",
];

/// The video extensions upstream recognizes (its `MediaFileExtensions`).
const VIDEO_EXTENSIONS: &[&str] = &[
    "webm", "m4v", "3gp", "nsv", "ty", "strm", "rm", "rmvb", "m3u", "ifo", "mov", "qt", "divx",
    "xvid", "bivx", "nrg", "pva", "wmv", "asf", "asx", "ogm", "ogv", "m2v", "avi", "bin", "dat",
    "dvr-ms", "mpg", "mpeg", "mp4", "avc", "vp3", "svq3", "nuv", "viv", "dv", "fli", "flv", "wpl",
    "img", "iso", "vob", "mkv", "mk3d", "ts", "wtv", "m2ts",
];

/// What changed less than this long ago keeps being hashed.
const RECHECK_FOR: Duration = Duration::from_secs(60 * 60);

/// Upstream's `WatchFolderItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchItem {
    pub download_id: String,
    pub title: String,
    pub output_path: PathBuf,
    pub total_size: i64,
    pub hash: String,
    pub last_changed: SystemTime,
    pub status: DownloadItemStatus,
    pub remaining_time: Option<Duration>,
}

/// Upstream's `ExcludedFilesRegex`: `^\.(_|unmanic|DS_Store$)|^Thumbs\.db$`.
fn excluded_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("._")
        || lower.starts_with(".unmanic")
        || lower == ".ds_store"
        || lower == "thumbs.db"
}

/// Upstream's `ExcludedExtraFilesRegex`: trailers and other extras.
fn extra_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    let Some((stem, _)) = lower.rsplit_once('.') else {
        return false;
    };
    [
        "trailer",
        "other",
        "behindthescenes",
        "deleted",
        "featurette",
        "interview",
        "scene",
        "short",
    ]
    .iter()
    .any(|kind| stem.ends_with(&format!("-{kind}")))
}

fn is_video(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| VIDEO_EXTENSIONS.contains(&extension.to_lowercase().as_str()))
}

fn nanos(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

/// Every file under `folder`, sorted.
fn files_under(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(current) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn file_size(path: &Path) -> i64 {
    std::fs::metadata(path)
        .map(|metadata| i64::try_from(metadata.len()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .unwrap_or(UNIX_EPOCH)
}

/// Upstream's `GetHash` of a file: its path, last write and size.
fn file_hash_input(path: &Path, out: &mut String) {
    let _ = write!(
        out,
        "{}{}{}",
        path.display(),
        nanos(modified(path)),
        file_size(path)
    );
}

fn sha1_hex(text: &str) -> String {
    Sha1::digest(text.as_bytes())
        .iter()
        .fold(String::new(), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

/// Upstream's `GetItems`: folders and video files in `watch_folder`,
/// complete once unchanged for `wait`; `last` is the previous scan's.
pub(crate) fn scan(
    watch_folder: &Path,
    last: &HashMap<String, WatchItem>,
    wait: Duration,
    now: SystemTime,
) -> Vec<WatchItem> {
    let Ok(entries) = std::fs::read_dir(watch_folder) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    let mut items = Vec::new();
    for path in entries {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if excluded_name(&name) {
            continue;
        }
        let is_dir = path.is_dir();
        if is_dir && SPECIAL_FOLDERS.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        if !is_dir && (!is_video(&name) || extra_file(&name)) {
            continue;
        }
        // Upstream: a folder by its creation time, a file by its last write.
        let stamp = if is_dir {
            std::fs::metadata(&path)
                .and_then(|metadata| metadata.created())
                .unwrap_or_else(|_| modified(&path))
        } else {
            modified(&path)
        };
        let mut item = WatchItem {
            download_id: format!("{name}_{}", nanos(stamp)),
            title: name,
            output_path: path.clone(),
            total_size: 0,
            hash: String::new(),
            last_changed: now,
            status: DownloadItemStatus::Completed,
            remaining_time: Some(Duration::ZERO),
        };
        let old = last.get(&item.download_id);
        // Upstream's `PreCheckWatchItemExpiry`: an hour unchanged, no
        // more hashing.
        if let Some(old) = old
            .filter(|old| now.duration_since(old.last_changed).unwrap_or_default() >= RECHECK_FOR)
        {
            item.total_size = old.total_size;
            item.hash.clone_from(&old.hash);
            item.last_changed = old.last_changed;
            items.push(item);
            continue;
        }
        if is_dir {
            let files = files_under(&path);
            item.total_size = files.iter().map(|file| file_size(file)).sum();
            let mut input = format!("{}{}", path.display(), nanos(modified(&path)));
            for file in &files {
                let mut one = String::new();
                file_hash_input(file, &mut one);
                input.push_str(&sha1_hex(&one));
            }
            item.hash = sha1_hex(&input);
        } else {
            item.total_size = file_size(&path);
            let mut input = String::new();
            file_hash_input(&path, &mut input);
            item.hash = sha1_hex(&input);
        }
        // Upstream's `UpdateWatchItemExpiry`.
        item.last_changed = match old {
            Some(old) if old.hash == item.hash => old.last_changed,
            _ => now,
        };
        let waited = now.duration_since(item.last_changed).unwrap_or_default();
        if let Some(remaining) = wait.checked_sub(waited).filter(|left| !left.is_zero()) {
            item.remaining_time = Some(remaining);
            item.status = DownloadItemStatus::Downloading;
        }
        items.push(item);
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_upstream_filters() {
        assert!(
            excluded_name("._x") && excluded_name("Thumbs.db") && !excluded_name("Show"),
            "macOS resource forks and Thumbs.db are skipped, other names kept"
        );
        assert!(
            extra_file("Show-trailer.mkv") && !extra_file("Show.S01E01.mkv"),
            "a trailer is an extra file, an episode is not"
        );
        assert!(
            is_video("a.MKV") && !is_video("a.nfo"),
            "the video check ignores case and refuses other files"
        );
    }

    #[test]
    fn items_complete_once_unchanged_for_the_wait() {
        let folder = std::env::temp_dir().join(format!("watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Show.S01E01/sub")).unwrap();
        std::fs::create_dir_all(folder.join("@eaDir")).unwrap();
        std::fs::write(folder.join("Show.S01E01/sub/a.mkv"), b"12345").unwrap();
        std::fs::write(folder.join("Show.S01E02.mkv"), b"123").unwrap();
        std::fs::write(folder.join("notes.txt"), b"x").unwrap();
        let now = SystemTime::now();
        let wait = Duration::from_secs(30);
        let first = scan(&folder, &HashMap::new(), wait, now);
        let titles: Vec<&str> = first.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["Show.S01E01", "Show.S01E02.mkv"]);
        assert_eq!(first[0].total_size, 5);
        assert_eq!(
            first[0].status,
            DownloadItemStatus::Downloading,
            "just seen"
        );
        let last: HashMap<String, WatchItem> = first
            .into_iter()
            .map(|item| (item.download_id.clone(), item))
            .collect();
        let later = scan(&folder, &last, wait, now + Duration::from_secs(31));
        assert!(
            later
                .iter()
                .all(|item| item.status == DownloadItemStatus::Completed),
            "items unchanged past the wait are completed: {later:?}"
        );
        let _ = std::fs::remove_dir_all(&folder);
    }
}
