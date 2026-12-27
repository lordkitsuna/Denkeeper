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
/// In dry run mode (D178), where the probe can't be written, the folder's
/// permissions answer instead.
#[must_use]
pub fn folder_writable(path: &str) -> bool {
    if crate::dry_run::active() {
        return rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok();
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.subsec_nanos());
    let probe = Path::new(path).join(format!(
        ".denkeeper-write-test-{}-{nanos}",
        std::process::id()
    ));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    if written && let Err(error) = std::fs::remove_file(&probe) {
        tracing::warn!(path = %probe.display(), %error, "couldn't remove write probe");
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
    // Cleaned once, not once per folder entry.
    let known: std::collections::HashSet<String> =
        series_paths.iter().map(|path| clean_path(path)).collect();
    for entry in entries.flatten() {
        is_empty = false;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !entry.path().is_dir() || SPECIAL_FOLDERS.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        let full = clean_path(&format!("{root}/{name}"));
        if !known.contains(&full) {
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

/// A mounted filesystem, as `/proc/self/mountinfo` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// The device or share (`/dev/sda1`, `server:/export`).
    pub source: String,
    /// Where it is mounted.
    pub point: String,
    pub fs_type: String,
}

/// Filesystems that aren't storage (upstream lists only fixed and network
/// drives; Mono reports these as other kinds).
const PSEUDO_FILESYSTEMS: [&str; 24] = [
    "autofs",
    "binfmt_misc",
    "bpf",
    "cgroup",
    "cgroup2",
    "configfs",
    "debugfs",
    "devpts",
    "devtmpfs",
    "efivarfs",
    "fusectl",
    "hugetlbfs",
    "mqueue",
    "nsfs",
    "proc",
    "pstore",
    "ramfs",
    "rpc_pipefs",
    "securityfs",
    "selinuxfs",
    "squashfs",
    "sysfs",
    "tmpfs",
    "tracefs",
];

/// `\040`-style escapes in mountinfo fields.
fn unescape_mount(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && let Ok(code) = u8::from_str_radix(&text[index + 1..index + 4], 8)
        {
            out.push(code);
            index += 4;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads mountinfo text (`/proc/self/mountinfo`'s format).
#[must_use]
pub fn parse_mountinfo(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let point = before.split(' ').nth(4)?;
            let mut rest = after.split(' ');
            let fs_type = rest.next()?;
            let source = rest.next()?;
            Some(Mount {
                source: unescape_mount(source),
                point: unescape_mount(point),
                fs_type: fs_type.to_owned(),
            })
        })
        .collect()
}

/// Blocking: the mounted filesystems; none when they can't be read.
#[must_use]
pub fn mounts() -> Vec<Mount> {
    std::fs::read_to_string("/proc/self/mountinfo")
        .map(|text| parse_mountinfo(&text))
        .unwrap_or_default()
}

/// Upstream's `GetFixedDisksRootPaths` filter: storage, not a pseudo
/// filesystem, and not under the folders upstream leaves out (`/boot`,
/// `/etc`, container runtimes' storage, Time Machine).
#[must_use]
pub fn is_storage(mount: &Mount) -> bool {
    let point = mount.point.as_str();
    let under = |folder: &str| point == folder || point.starts_with(&format!("{folder}/"));
    !PSEUDO_FILESYSTEMS.contains(&mount.fs_type.as_str())
        && ![
            "/boot",
            "/etc",
            "/var/lib/docker",
            "/var/lib/rancher",
            "/var/lib/kubelet",
        ]
        .iter()
        .any(|folder| under(folder))
        && !point.contains("/docker/aufs")
        && !point.contains("/.timemachine")
}

/// The mount holding `path`: the one with the longest mount point above it.
#[must_use]
pub fn mount_of<'a>(mounts: &'a [Mount], path: &str) -> Option<&'a Mount> {
    let path = clean_path(path);
    mounts
        .iter()
        .filter(|mount| {
            mount.point == "/" || mount.point == path || is_parent_path(&mount.point, &path)
        })
        .max_by_key(|mount| mount.point.len())
}

/// Blocking: bytes free to the user and in all, `None` when unknown.
#[must_use]
pub fn space(path: &str) -> Option<(i64, i64)> {
    let stats = rustix::fs::statvfs(path).ok()?;
    let block = stats.f_frsize;
    Some((
        i64::try_from(stats.f_bavail.saturating_mul(block)).ok()?,
        i64::try_from(stats.f_blocks.saturating_mul(block)).ok()?,
    ))
}

/// Bytes free where the folder `path` is (or would be). Blocking: it
/// walks up to a folder that exists and asks `statvfs`.
#[must_use]
pub fn free_space(path: &str) -> Option<i64> {
    let mut path = Path::new(path);
    while !path.exists() {
        path = path.parent()?;
    }
    let stats = rustix::fs::statvfs(path).ok()?;
    i64::try_from(stats.f_bavail.saturating_mul(stats.f_frsize)).ok()
}

/// Upstream's `SpecialFolders`, hidden from folder listings.
const LISTING_HIDDEN: [&str; 20] = [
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

/// Whether upstream hides a folder name from listings (`SpecialFolders`).
#[must_use]
pub fn is_special_folder(name: &str) -> bool {
    LISTING_HIDDEN.contains(&name.to_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert!(is_valid_path("/tv"), "an absolute path is valid");
        assert!(!is_valid_path("tv"), "a relative path is not valid");
        assert!(
            !is_valid_path("/tv/../etc"),
            "a path that climbs up is not valid"
        );
        assert!(!is_valid_path(""), "an empty path is not valid");
        assert_eq!(clean_path("/tv//shows/./"), "/tv/shows");
        assert_eq!(clean_path("/"), "/");
        assert!(
            is_parent_path("/tv", "/tv/a"),
            "a folder is the parent of what it holds"
        );
        assert!(
            !is_parent_path("/tv", "/tvx/a"),
            "a folder whose name starts the same is no child"
        );
        assert!(
            !is_parent_path("/tv", "/tv"),
            "a folder is not its own parent"
        );
        assert!(
            is_parent_path("/", "/tv"),
            "the root is the parent of every folder"
        );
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
        assert!(
            details.accessible,
            "a temporary folder can be read: {details:?}"
        );
        assert!(
            !details.is_empty,
            "a folder holding folders and a file is not empty: {details:?}"
        );
        assert_eq!(details.unmapped, vec!["A show".to_owned()]);
        assert!(
            details.total_space.unwrap() >= details.free_space.unwrap(),
            "the free space is part of the total: {details:?}"
        );
        assert!(
            folder_writable(&path),
            "a temporary folder can be written to"
        );
        assert_eq!(
            std::fs::read_dir(root.path()).unwrap().count(),
            5,
            "probe removed"
        );

        let missing = folder_details(&format!("{path}/nope"), &[]);
        assert_eq!(missing, FolderDetails::default());
    }

    #[test]
    fn mounts_are_read_and_storage_kept() {
        let text = "22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
                    23 22 0:5 / /proc rw - proc proc rw\n\
                    24 22 0:40 / /mnt/My\\040Media rw - nfs4 nas:/media rw\n\
                    25 22 8:2 / /boot rw - ext4 /dev/sda2 rw\n\
                    26 22 0:41 / /run rw - tmpfs tmpfs rw\n";
        let mounts = parse_mountinfo(text);
        assert_eq!(mounts.len(), 5);
        assert_eq!(mounts[2].point, "/mnt/My Media");
        let kept: Vec<&str> = mounts
            .iter()
            .filter(|mount| is_storage(mount))
            .map(|mount| mount.point.as_str())
            .collect();
        assert_eq!(kept, ["/", "/mnt/My Media"]);
        assert_eq!(
            mount_of(&mounts, "/mnt/My Media/TV/Show").map(|mount| mount.source.as_str()),
            Some("nas:/media")
        );
        assert_eq!(
            mount_of(&mounts, "/srv/tv").map(|mount| mount.point.as_str()),
            Some("/")
        );
    }
}
