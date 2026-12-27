//! [`Folders`]: where the server keeps files of its own beside the config
//! file, the covers (D67) and a restore waiting for the next start (D61).
//! `main` works them out once and hands them to the routes, the UI and the
//! commands, so a test gives each app a temporary folder of its own.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::backup_restore::STAGING_FOLDER;
use crate::media_cover::FOLDER as COVERS_FOLDER;

/// The server's own folders. Cloning shares them.
#[derive(Debug, Clone)]
pub struct Folders {
    covers: Arc<Path>,
    restore_staging: Arc<Path>,
}

impl Folders {
    /// The folders the server runs with: `MediaCover/` and
    /// `denkeeper-restore/` beside the config file at `config`
    /// (upstream's app data folder), or in the working directory without
    /// one.
    #[must_use]
    pub fn beside_config(config: Option<&Path>) -> Self {
        let parent = config
            .and_then(Path::parent)
            .filter(|parent| !parent.as_os_str().is_empty());
        let beside = |name: &str| -> Arc<Path> {
            parent
                .map_or_else(|| PathBuf::from(name), |parent| parent.join(name))
                .into()
        };
        Self {
            covers: beside(COVERS_FOLDER),
            restore_staging: beside(STAGING_FOLDER),
        }
    }

    /// The same folders in `root` instead of beside a config file: a
    /// test's temporary folder.
    #[must_use]
    pub fn under(root: &Path) -> Self {
        Self {
            covers: root.join(COVERS_FOLDER).into(),
            restore_staging: root.join(STAGING_FOLDER).into(),
        }
    }

    /// `MediaCover/`: the series' covers, and under it the movies'
    /// ([`media_cover::movie_root`](crate::media_cover::movie_root)) and
    /// the artists' and albums' (`music_covers`).
    #[must_use]
    pub fn covers(&self) -> &Path {
        &self.covers
    }

    /// Where a restored dump waits for the next start, and an uploaded
    /// backup until it is restored.
    #[must_use]
    pub fn restore_staging(&self) -> &Path {
        &self.restore_staging
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beside_the_config_file_or_in_the_working_directory() {
        let folders = Folders::beside_config(Some(Path::new("/srv/denkeeper/config.toml")));
        assert_eq!(folders.covers(), Path::new("/srv/denkeeper/MediaCover"));
        assert_eq!(
            folders.restore_staging(),
            Path::new("/srv/denkeeper/denkeeper-restore")
        );
        for config in [None, Some(Path::new("config.toml"))] {
            let folders = Folders::beside_config(config);
            assert_eq!(
                folders.covers(),
                Path::new("MediaCover"),
                "{config:?}: the working directory"
            );
            assert_eq!(
                folders.restore_staging(),
                Path::new("denkeeper-restore"),
                "{config:?}: the working directory"
            );
        }
        let folders = Folders::under(Path::new("/tmp/test"));
        assert_eq!(folders.covers(), Path::new("/tmp/test/MediaCover"));
        assert_eq!(
            folders.restore_staging(),
            Path::new("/tmp/test/denkeeper-restore")
        );
    }
}
