//! Filesystem checks behind root folders (D17): path rules as upstream's
//! `PathExtensions` and path validators apply them on Linux, and folder
//! details read on the blocking pool with a time limit.
//!
//! Paths compare case-sensitively, as on Linux, after [`clean_path`].

use std::path::Path;
use std::time::Duration;

/// Upstream's `SystemFolders` on Linux.
const SYSTEM_FOLDERS: &[&str] = &[
    "/bin",
    "/boot",
    "/lib",
    "/sbin",
    "/proc",
    "/usr/bin",
    "/usr/sbin",
    "/usr/local/bin",
    "/usr/local/sbin",
];

/// Upstream's `RootFolderService.SpecialFolders`, never listed as unmapped.
const SPECIAL_FOLDERS: &[&str] = &[
    "$recycle.bin",
    "system volume information",
    "recycler",
    "lost+found",
    ".appledb",
    ".appledesktop",
    ".appledouble",
    "@eadir",
    ".grab",
];

/// How long one folder's details may take before it shows as inaccessible.
pub const DETAILS_TIMEOUT: Duration = Duration::from_secs(5);

/// Absolute, no NUL, no `..` segment (upstream's `IsPathValid` off Windows).
#[must_use]
pub fn is_valid_path(path: &str) -> bool {
    path.starts_with('/') && !path.contains('\0') && !path.split('/').any(|segment| segment == "..")
}

/// Without trailing `/` (`/` itself stays), and without `//` or `/./` runs.
#[must_use]
pub fn clean_path(path: &str) -> String {
    let mut clean = String::with_capacity(path.len());
    for segment in path
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
    {
        clean.push('/');
        clean.push_str(segment);
    }
    if clean.is_empty() {
        clean.push('/');
    }
    clean
}

/// `parent` holds `child` (both clean), not counting equality.
#[must_use]
pub fn is_parent_path(parent: &str, child: &str) -> bool {
    if parent == "/" {
        return child != "/";
    }
    child
        .strip_prefix(parent)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// "set to" or "child of", as upstream words its folder validators.
#[must_use]
pub fn relationship(folder: &str, path: &str) -> Option<&'static str> {
    if folder == path {
        Some("set to")
    } else if is_parent_path(folder, path) {
        Some("child of")
    } else {
        None
    }
}

/// The system folder `path` is or is inside, with the relationship.
#[must_use]
pub fn system_folder(path: &str) -> Option<(&'static str, &'static str)> {
    SYSTEM_FOLDERS
        .iter()
        .find_map(|folder| relationship(folder, path).map(|relation| (relation, *folder)))
}

/// The folder the running binary is in, cleaned.
#[must_use]
pub fn startup_folder() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let folder = exe.parent()?.to_str()?;
    Some(clean_path(folder))
}

/// The effective user, for upstream's "not writable by user" message.
#[must_use]
pub fn user_name() -> String {
    std::env::var("USER").unwrap_or_else(|_| format!("uid {}", rustix::process::geteuid().as_raw()))
}

/// Blocking: an existing directory (following links).
#[must_use]
pub fn folder_exists(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Blocking: creates and removes a probe file, as upstream's `FolderWritable`.
#[must_use]
pub fn folder_writable(path: &str) -> bool {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.subsec_nanos());
    let probe = Path::new(path).join(format!(
        ".sonarr-rs-write-test-{}-{nanos}",
        std::process::id()
    ));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    if written {
        if let Err(error) = std::fs::remove_file(&probe) {
            tracing::warn!(path = %probe.display(), %error, "couldn't remove write probe");
        }
    }
    written
}

/// What a root folder looks like on disk right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderDetails {
    pub accessible: bool,
    pub is_empty: bool,
    /// Bytes available to the user; `None` when unknown.
    pub free_space: Option<i64>,
    pub total_space: Option<i64>,
    /// Names of subfolders no series uses, sorted ignoring case.
    pub unmapped: Vec<String>,
}

/// Blocking: details of `root` given every series path.
#[must_use]
pub fn folder_details(root: &str, series_paths: &[String]) -> FolderDetails {
    let Ok(entries) = std::fs::read_dir(root) else {
        return FolderDetails::default();
    };
    let mut is_empty = true;
    let mut unmapped = Vec::new();
    for entry in entries.flatten() {
        is_empty = false;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !entry.path().is_dir() || SPECIAL_FOLDERS.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        let full = clean_path(&format!("{root}/{name}"));
        if !series_paths.iter().any(|path| clean_path(path) == full) {
            unmapped.push(name);
        }
    }
    unmapped.sort_by_key(|name| name.to_lowercase());
    let (free_space, total_space) = match rustix::fs::statvfs(root) {
        Ok(stats) => {
            let block = stats.f_frsize;
            (
                i64::try_from(stats.f_bavail.saturating_mul(block)).ok(),
                i64::try_from(stats.f_blocks.saturating_mul(block)).ok(),
            )
        }
        Err(error) => {
            tracing::warn!(%root, %error, "statvfs failed");
            (None, None)
        }
    };
    FolderDetails {
        accessible: true,
        is_empty,
        free_space,
        total_space,
        unmapped,
    }
}

/// [`folder_details`] on the blocking pool. With a `limit`, a folder that
/// doesn't answer in time shows as inaccessible; the stuck read keeps one
/// blocking thread until the filesystem answers.
pub async fn folder_details_within(
    root: String,
    series_paths: Vec<String>,
    limit: Option<Duration>,
) -> FolderDetails {
    let path = root.clone();
    let task = tokio::task::spawn_blocking(move || folder_details(&root, &series_paths));
    let joined = match limit {
        Some(limit) => match tokio::time::timeout(limit, task).await {
            Ok(joined) => joined,
            Err(_) => {
                tracing::warn!(root = %path, ?limit, "root folder didn't answer in time");
                return FolderDetails::default();
            }
        },
        None => task.await,
    };
    joined.unwrap_or_else(|error| {
        tracing::error!(root = %path, %error, "reading root folder details failed");
        FolderDetails::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert!(is_valid_path("/tv"));
        assert!(!is_valid_path("tv"));
        assert!(!is_valid_path("/tv/../etc"));
        assert!(!is_valid_path(""));
        assert_eq!(clean_path("/tv//shows/./"), "/tv/shows");
        assert_eq!(clean_path("/"), "/");
        assert!(is_parent_path("/tv", "/tv/a"));
        assert!(!is_parent_path("/tv", "/tvx/a"));
        assert!(!is_parent_path("/tv", "/tv"));
        assert!(is_parent_path("/", "/tv"));
        assert_eq!(system_folder("/usr/bin/x"), Some(("child of", "/usr/bin")));
        assert_eq!(system_folder("/boot"), Some(("set to", "/boot")));
        assert_eq!(system_folder("/usr"), None);
    }

    #[test]
    fn details_list_unmapped_folders_but_not_series_or_special_ones() {
        let root = tempfile::tempdir().unwrap();
        let path = clean_path(root.path().to_str().unwrap());
        for name in ["b show", "A show", "lost+found", "@eaDir"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        std::fs::write(root.path().join("file.txt"), "x").unwrap();
        let details = folder_details(&path, &[format!("{path}/b show")]);
        assert!(details.accessible);
        assert!(!details.is_empty);
        assert_eq!(details.unmapped, vec!["A show".to_owned()]);
        assert!(details.total_space.unwrap() >= details.free_space.unwrap());
        assert!(folder_writable(&path));
        assert_eq!(
            std::fs::read_dir(root.path()).unwrap().count(),
            5,
            "probe removed"
        );

        let missing = folder_details(&format!("{path}/nope"), &[]);
        assert_eq!(missing, FolderDetails::default());
    }
}
