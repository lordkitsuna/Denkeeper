//! What the media management settings ask of files and folders (D93):
//! permissions and group (upstream's `MediaFileAttributeService` and
//! `DiskProvider.SetPermissions`), the file date from the air date
//! (`UpdateEpisodeFileService`) and removing empty folders
//! (`DiskProvider.RemoveEmptySubfolders`). All blocking: run them off the
//! runtime. A failure is logged and left, as upstream's are.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local, TimeZone, Utc};
use denkeeper_api::MediaManagementSettingsResource;

/// "Set Permissions": the mode for folders and the group, when it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permissions {
    /// The folder mode from "chmod Folder"; files drop the execute bits.
    mode: u32,
    /// A three-digit mask keeps the setuid, setgid and sticky bits already
    /// there; a four-digit one sets them.
    keep_special: bool,
    group: Option<u32>,
}

impl Permissions {
    /// The settings' permissions; `None` when they are off or the mask
    /// isn't octal. The API refuses such a mask on saving
    /// ([`is_valid_folder_mask`]); one saved before it did is logged and
    /// left unapplied.
    #[must_use]
    pub fn from_settings(settings: &MediaManagementSettingsResource) -> Option<Self> {
        if !settings.set_permissions_linux {
            return None;
        }
        let mask = settings.chmod_folder.trim();
        let Some(mode) = u32::from_str_radix(mask, 8)
            .ok()
            .filter(|mode| *mode <= 0o7777)
        else {
            tracing::warn!(
                mask,
                "chmod Folder is not an octal mask; permissions not applied"
            );
            return None;
        };
        let group = match settings.chown_group.trim() {
            "" => None,
            name => {
                let gid = group_id(name);
                if gid.is_none() {
                    tracing::warn!(group = name, "chown group not found; only chmod applied");
                }
                gid
            }
        };
        Some(Self {
            mode,
            keep_special: mask.len() < 4,
            group,
        })
    }

    /// Applies the mode (without execute bits on a file) and the group.
    pub fn apply(&self, path: &Path) {
        if let Err(error) = self.try_apply(path) {
            tracing::warn!(path = %path.display(), %error, "unable to apply permissions");
        }
    }

    fn try_apply(&self, path: &Path) -> io::Result<()> {
        let metadata = fs::metadata(path)?;
        let mut mode = if metadata.is_file() {
            self.mode & !0o111
        } else {
            self.mode
        };
        if self.keep_special {
            mode |= metadata.permissions().mode() & 0o7000;
        }
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        if let Some(group) = self.group {
            std::os::unix::fs::chown(path, None, Some(group))?;
        }
        Ok(())
    }
}

/// Upstream's `FolderChmodValidator` (`DiskProvider.IsValidFolderPermissionMask`):
/// an octal mask with at least full owner permissions (`7xx`); a leading
/// zero is allowed (`0775`). Upstream refuses setuid, setgid and sticky
/// bits; here a four-digit mask may set them (D93), so `2775` passes.
#[must_use]
pub fn is_valid_folder_mask(mask: &str) -> bool {
    mask.bytes().all(|digit| (b'0'..=b'7').contains(&digit))
        && u32::from_str_radix(mask, 8)
            .is_ok_and(|mode| mode & !0o7777 == 0 && mode & 0o700 == 0o700)
}

/// A group's id: a number as given, else its line in `/etc/group`.
fn group_id(name: &str) -> Option<u32> {
    if let Ok(id) = name.parse() {
        return Some(id);
    }
    let groups = fs::read_to_string("/etc/group").ok()?;
    group_in(&groups, name)
}

fn group_in(groups: &str, name: &str) -> Option<u32> {
    groups.lines().find_map(|line| {
        let mut fields = line.split(':');
        (fields.next()? == name)
            .then(|| fields.nth(1)?.parse().ok())
            .flatten()
    })
}

/// Upstream's "Change File Date": the time the file should carry for the
/// first episode's air time, or `None` to leave it.
#[must_use]
pub fn file_date(setting: &str, air_date_utc: Option<DateTime<Utc>>) -> Option<SystemTime> {
    let air = air_date_utc?;
    let when = match setting {
        "localAirDate" => air,
        // Upstream: the UTC wall time, as if it were local.
        "utcAirDate" => Local
            .from_local_datetime(&air.naive_utc())
            .earliest()?
            .with_timezone(&Utc),
        _ => return None,
    };
    // Before 1970 can't be set: upstream uses the epoch.
    Some(if when.timestamp() < 0 {
        SystemTime::UNIX_EPOCH
    } else {
        SystemTime::from(when)
    })
}

/// Sets the file's modification time to `when` unless it already has that
/// second, keeping its own fraction of a second (as upstream does).
pub fn set_file_date(path: &Path, when: SystemTime) {
    if crate::dry_run::active() {
        return;
    }
    let result = (|| {
        let file = fs::File::options().write(true).open(path)?;
        let old = file.metadata()?.modified()?;
        let seconds = |time: SystemTime| {
            time.duration_since(SystemTime::UNIX_EPOCH)
                .map(|since| since.as_secs())
                .unwrap_or(0)
        };
        if seconds(old) == seconds(when) {
            return Ok(false);
        }
        let fraction = old
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|since| since.subsec_nanos())
            .unwrap_or(0);
        let target = SystemTime::UNIX_EPOCH + Duration::new(seconds(when), fraction);
        file.set_modified(target)?;
        Ok::<_, io::Error>(true)
    })();
    match result {
        Ok(true) => tracing::debug!(path = %path.display(), "file date changed"),
        Ok(false) => {}
        Err(error) => tracing::warn!(path = %path.display(), %error, "unable to set the file date"),
    }
}

/// Upstream's `RemoveEmptySubfolders`: every folder under `folder` holding
/// no file at any depth goes; `folder` itself stays.
pub fn remove_empty_subfolders(folder: &Path) {
    if crate::dry_run::active() {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let path = entry.path();
            remove_empty_subfolders(&path);
            if is_empty(&path)
                && let Err(error) = fs::remove_dir(&path)
            {
                tracing::debug!(path = %path.display(), %error, "empty folder not removed");
            }
        }
    }
}

/// A folder with nothing in it (a missing one counts as not empty).
#[must_use]
pub fn is_empty(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_none())
}

/// Upstream's `RemoveEmptySeriesFolder` after a scan, and the clean-up
/// after an episode file is deleted: empty subfolders go, then the series
/// folder itself when nothing is left in it.
pub fn remove_empty_series_folder(series_folder: &Path) {
    if crate::dry_run::active() {
        return;
    }
    remove_empty_subfolders(series_folder);
    if is_empty(series_folder) {
        match fs::remove_dir(series_folder) {
            Ok(()) => {
                tracing::info!(folder = %series_folder.display(), "empty series folder deleted")
            }
            Err(error) => {
                tracing::debug!(folder = %series_folder.display(), %error, "empty series folder not removed");
            }
        }
    }
}

/// The folders from `series_folder` down to `file`'s that don't exist
/// yet: placing the file will make them (upstream's `EnsureEpisodeFolder`).
#[must_use]
pub fn missing_folders(series_folder: &Path, file: &Path) -> Vec<std::path::PathBuf> {
    let mut missing = Vec::new();
    let mut folder = file.parent();
    while let Some(current) = folder {
        if !current.starts_with(series_folder) || current.exists() {
            break;
        }
        missing.push(current.to_path_buf());
        folder = current.parent();
    }
    missing.reverse();
    missing
}

/// After a file is placed by an import or a rename (upstream's
/// `EpisodeFileMovingService`): its date from the air time, its
/// permissions, and the permissions of the folders the move made.
pub fn after_placing(
    settings: &MediaManagementSettingsResource,
    file: &Path,
    air_date_utc: Option<DateTime<Utc>>,
    made_folders: &[std::path::PathBuf],
) {
    if crate::dry_run::active() {
        return;
    }
    if let Some(when) = file_date(&settings.file_date, air_date_utc) {
        set_file_date(file, when);
    }
    if let Some(permissions) = Permissions::from_settings(settings) {
        for folder in made_folders {
            permissions.apply(folder);
        }
        permissions.apply(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(on: bool, mask: &str, group: &str) -> MediaManagementSettingsResource {
        MediaManagementSettingsResource {
            set_permissions_linux: on,
            chmod_folder: mask.to_owned(),
            chown_group: group.to_owned(),
            ..MediaManagementSettingsResource::default()
        }
    }

    #[test]
    fn permissions_read_the_mask_and_group() {
        assert_eq!(
            Permissions::from_settings(&settings(false, "755", "")),
            None
        );
        let read = Permissions::from_settings(&settings(true, "2775", "100")).unwrap();
        assert_eq!(
            (read.mode, read.keep_special, read.group),
            (0o2775, false, Some(100))
        );
        assert!(
            Permissions::from_settings(&settings(true, "75x", "")).is_none(),
            "a mask that isn't octal is refused"
        );
        assert_eq!(
            group_in("root:x:0:\nmedia:x:1234:alice,bob\n", "media"),
            Some(1234)
        );
        assert_eq!(group_in("root:x:0:\n", "media"), None);
    }

    #[test]
    fn folder_masks_are_checked_as_upstreams() {
        for valid in ["755", "700", "777", "0775", "00750", "2775", "1777"] {
            assert!(is_valid_folder_mask(valid), "{valid} is a folder mask");
        }
        for invalid in ["", "75x", "+755", "644", "2675", "17777", "-755", " 755"] {
            assert!(
                !is_valid_folder_mask(invalid),
                "{invalid:?} is not a folder mask"
            );
        }
    }

    #[test]
    fn files_lose_execute_bits_and_folders_keep_them() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("episode.mkv");
        fs::write(&file, "x").unwrap();
        let permissions = Permissions::from_settings(&settings(true, "775", "")).unwrap();
        permissions.apply(&file);
        permissions.apply(folder.path());
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o7777,
            0o664
        );
        assert_eq!(
            fs::metadata(folder.path()).unwrap().permissions().mode() & 0o7777,
            0o775
        );
    }

    #[test]
    fn file_dates_follow_the_setting() {
        let air = Utc.with_ymd_and_hms(2020, 1, 2, 3, 4, 5).unwrap();
        assert_eq!(file_date("none", Some(air)), None);
        assert_eq!(file_date("localAirDate", None), None);
        assert_eq!(
            file_date("localAirDate", Some(air)),
            Some(SystemTime::from(air))
        );
        let old = Utc.with_ymd_and_hms(1960, 1, 1, 0, 0, 0).unwrap();
        assert_eq!(
            file_date("localAirDate", Some(old)),
            Some(SystemTime::UNIX_EPOCH)
        );
        assert!(
            file_date("utcAirDate", Some(air)).is_some(),
            "the UTC air date sets the file's date"
        );

        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("episode.mkv");
        fs::write(&file, "x").unwrap();
        set_file_date(&file, SystemTime::from(air));
        let modified = fs::metadata(&file).unwrap().modified().unwrap();
        assert_eq!(DateTime::<Utc>::from(modified).timestamp(), air.timestamp());
    }

    #[test]
    fn missing_folders_are_listed_from_the_top() {
        let folder = tempfile::tempdir().unwrap();
        let series = folder.path().join("Show");
        let file = series.join("Season 1/Extras/e.mkv");
        assert_eq!(
            missing_folders(&series, &file),
            [
                series.clone(),
                series.join("Season 1"),
                series.join("Season 1/Extras")
            ]
        );
        fs::create_dir_all(series.join("Season 1")).unwrap();
        assert_eq!(
            missing_folders(&series, &file),
            [series.join("Season 1/Extras")]
        );
    }

    #[test]
    fn empty_folders_go_and_full_ones_stay() {
        let folder = tempfile::tempdir().unwrap();
        let series = folder.path().join("Show");
        fs::create_dir_all(series.join("Season 1/Subs")).unwrap();
        fs::create_dir_all(series.join("Season 2")).unwrap();
        fs::write(series.join("Season 2/episode.mkv"), "x").unwrap();
        remove_empty_series_folder(&series);
        assert!(
            !series.join("Season 1").exists(),
            "an empty season folder goes, with its empty subfolder"
        );
        assert!(
            series.join("Season 2/episode.mkv").exists(),
            "a season folder holding a file stays"
        );
        fs::remove_file(series.join("Season 2/episode.mkv")).unwrap();
        remove_empty_series_folder(&series);
        assert!(!series.exists(), "nothing left: the series folder goes too");
    }
}
