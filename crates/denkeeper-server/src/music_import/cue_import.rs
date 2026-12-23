//! Cue sheet images in an import (D191, 21e): before a download's or
//! a scanned folder's files are decided, each image its cue sheet cuts
//! into tracks is replaced by them ([`cue_split`]); after the import,
//! the staging folders go. The image and its sheet stay where they are.

use std::path::{Path, PathBuf};

use denkeeper_db::sqlx::PgPool;

use crate::dry_run::{self, PlannedKind};
use crate::import::media_files::{self, FoundFile};
use crate::music_import::cue_split::{self, CueImage, STAGING_FOLDER};
use denkeeper_profiles::Library;

/// The images cut for one import, with their tracks.
#[derive(Debug, Default)]
pub struct CutImages {
    cut: Vec<(CueImage, Vec<PathBuf>)>,
}

impl CutImages {
    /// `files` with each cut image replaced by its tracks.
    #[must_use]
    pub fn files(&self, files: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut out = Vec::with_capacity(files.len());
        for file in files {
            match self.cut.iter().find(|(image, _)| image.image.path == file) {
                Some((_, tracks)) => out.extend(tracks.iter().cloned()),
                None => out.push(file),
            }
        }
        out
    }

    /// The image `track` was cut from.
    #[must_use]
    pub fn image_of(&self, track: &Path) -> Option<&CueImage> {
        self.cut
            .iter()
            .find(|(_, tracks)| tracks.iter().any(|cut| cut == track))
            .map(|(image, _)| image)
    }

    /// Removes the staging folders: the tracks imported were moved out,
    /// the others go with them. Failures are logged.
    pub async fn clean_up(self) {
        if self.cut.is_empty() {
            return;
        }
        let folders: Vec<PathBuf> = self.cut.iter().map(|(image, _)| image.staging()).collect();
        let _ = tokio::task::spawn_blocking(move || {
            for folder in folders {
                if let Err(error) = std::fs::remove_dir_all(&folder) {
                    tracing::warn!(folder = %folder.display(), %error, "cut tracks' folder not removed");
                }
                // The shared staging folder, once empty.
                if let Some(parent) = folder.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
            }
        })
        .await;
    }
}

/// Whether `path` is a track cut here: such a file is always moved into
/// the library, whatever the import's mode, since it is Denkeeper's own.
#[must_use]
pub fn is_cut_track(path: &Path) -> bool {
    path.parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .is_some_and(|name| name == STAGING_FOLDER)
}

/// Cuts the images cue sheets under `root` (a folder) cut among `found`,
/// for `subject` (the download or folder, for logs and dry run). An
/// image that can't be cut is logged and imported whole, as before. In
/// dry run mode nothing is cut: each cut is planned.
pub async fn cut_images(
    pool: &PgPool,
    root: &Path,
    found: &[FoundFile],
    subject: &str,
) -> CutImages {
    let images = {
        let (root, found) = (root.to_path_buf(), found.to_vec());
        tokio::task::spawn_blocking(move || {
            let cues = media_files::list_cue_sheets(&root).unwrap_or_default();
            if cues.is_empty() {
                Vec::new()
            } else {
                cue_split::find_cue_images(&cues, &found)
            }
        })
        .await
        .unwrap_or_default()
    };
    let mut cut = CutImages::default();
    for image in images {
        if dry_run::active() {
            dry_run::plan_paths(
                pool,
                Library::Music,
                PlannedKind::CutImage,
                subject,
                &image.image.path,
                &image.staging(),
            )
            .await;
            continue;
        }
        let split = {
            let image = image.clone();
            tokio::task::spawn_blocking(move || cue_split::split_image(&image))
                .await
                .unwrap_or_else(|error| {
                    Err(cue_split::SplitError::Io(std::io::Error::other(error)))
                })
        };
        match split {
            Ok(tracks) => {
                tracing::info!(image = %image.image.path.display(), tracks = tracks.len(), "cue sheet image cut into tracks");
                cut.cut.push((image, tracks));
            }
            Err(error) => {
                tracing::warn!(image = %image.image.path.display(), %error, "cue sheet image not cut");
            }
        }
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_parser::cue_sheet::CueSheet;

    #[test]
    fn cut_tracks_replace_their_image_and_are_always_moved() {
        let image = CueImage {
            cue: PathBuf::from("/dl/Album/Album.cue"),
            image: FoundFile {
                path: PathBuf::from("/dl/Album/Album.flac"),
                relative_path: "Album.flac".to_owned(),
                size: 1,
                modified: None,
            },
            album: CueSheet::default(),
            tracks: Vec::new(),
        };
        let one = image.staging().join("01 - One.flac");
        assert_eq!(
            one,
            Path::new("/dl/Album/.denkeeper-split/Album/01 - One.flac")
        );
        let cut = CutImages {
            cut: vec![(image, vec![one.clone()])],
        };
        let other = PathBuf::from("/dl/Album/bonus.flac");
        assert_eq!(
            cut.files(vec![PathBuf::from("/dl/Album/Album.flac"), other.clone()]),
            [one.clone(), other.clone()]
        );
        assert_eq!(
            cut.image_of(&one)
                .map(|image| image.image.relative_path.as_str()),
            Some("Album.flac")
        );
        assert!(cut.image_of(&other).is_none());
        assert!(is_cut_track(&one));
        assert!(!is_cut_track(&other));
    }
}
