//! Cue sheet images in an import (D191, 21e): before a download's or
//! a scanned folder's files are decided, each image its cue sheet cuts
//! into tracks is replaced by them ([`cue_split`]); after the import,
//! the staging folders go. The image and its sheet stay where they are.

use std::io;
use std::path::{Component, Path, PathBuf};

use denkeeper_db::sqlx::PgPool;

use crate::dry_run::{self, PlannedKind};
use crate::import::media_files::{self, FoundFile};
use crate::music_import::cue_split::{self, CueImage, STAGING_FOLDER};
use denkeeper_profiles::Library;

/// The images cut for one import, with their tracks.
#[derive(Debug, Default)]
pub struct CutImages {
    cut: Vec<CutImage>,
    /// The staging folders this import made, each new (D192): removed by
    /// [`Self::clean_up`], and nothing else.
    staging: Vec<PathBuf>,
}

/// An image and the tracks cut from it.
#[derive(Debug)]
struct CutImage {
    image: CueImage,
    tracks: Vec<PathBuf>,
}

impl CutImages {
    /// `files` with each cut image replaced by its tracks.
    #[must_use]
    pub fn files(&self, files: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut out = Vec::with_capacity(files.len());
        for file in files {
            match self.cut.iter().find(|cut| cut.image.image.path == file) {
                Some(cut) => out.extend(cut.tracks.iter().cloned()),
                None => out.push(file),
            }
        }
        out
    }

    /// Every track cut, for the import's `ImportOptions::cut_tracks`:
    /// these exact paths are Denkeeper's own and always moved (D192).
    #[must_use]
    pub fn tracks(&self) -> Vec<PathBuf> {
        self.cut
            .iter()
            .flat_map(|cut| cut.tracks.iter().cloned())
            .collect()
    }

    /// The image `track` was cut from.
    #[must_use]
    pub fn image_of(&self, track: &Path) -> Option<&CueImage> {
        self.cut
            .iter()
            .find(|cut| cut.tracks.iter().any(|known| known == track))
            .map(|cut| &cut.image)
    }

    /// Removes the staging folders this import made: the tracks imported
    /// were moved out, the others go with them. Failures are logged.
    pub async fn clean_up(self) {
        if self.staging.is_empty() {
            return;
        }
        let folders = self.staging;
        crate::blocking::run("remove cue staging folders", move || {
            for folder in folders {
                remove_staging(&folder);
            }
        })
        .await;
    }
}

/// Removes a staging folder an import made; anything but a folder in its
/// place (a link) is left alone. Blocking.
fn remove_staging(folder: &Path) {
    match std::fs::symlink_metadata(folder) {
        Ok(metadata) if metadata.file_type().is_dir() => {
            if let Err(error) = std::fs::remove_dir_all(folder) {
                tracing::warn!(folder = %folder.display(), %error, "cut tracks' folder not removed");
            }
        }
        Ok(_) => {
            tracing::warn!(folder = %folder.display(), "cut tracks' folder replaced by something else; left");
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(folder = %folder.display(), %error, "cut tracks' folder not removed");
        }
    }
}

/// A staging folder of the import and the image folders made in it.
#[derive(Debug)]
struct StagingRoot {
    path: PathBuf,
    used: Vec<PathBuf>,
}

/// The image's folder under `root`, plain names only (`""` for `root`
/// itself); `None` if it isn't under `root`.
fn relative_folder(root: &Path, image: &Path) -> Option<PathBuf> {
    let relative = image.parent()?.strip_prefix(root).ok()?;
    relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
        .then(|| relative.to_path_buf())
}

/// A new folder for an image whose folder is `relative` under `root`: in
/// the first of the import's staging folders with no image of that
/// folder yet, else in a new one, so two images never share a folder
/// while a set's `CD1` and `CD2` stay side by side (D192). Blocking.
fn image_folder(
    staging_roots: &mut Vec<StagingRoot>,
    root: &Path,
    relative: &Path,
) -> io::Result<PathBuf> {
    let free = staging_roots
        .iter()
        .position(|staging| !staging.used.iter().any(|used| used == relative));
    let index = match free {
        Some(index) => index,
        None => {
            staging_roots.push(StagingRoot {
                path: cue_split::create_staging_root(root)?,
                used: Vec::new(),
            });
            staging_roots.len() - 1
        }
    };
    let staging = &mut staging_roots[index];
    let folder = cue_split::create_image_folder(&staging.path, relative)?;
    staging.used.push(relative.to_path_buf());
    Ok(folder)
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
    let mut roots: Vec<StagingRoot> = Vec::new();
    for image in images {
        let Some(relative) = relative_folder(root, &image.image.path) else {
            tracing::warn!(image = %image.image.path.display(), "cue sheet image outside the import's folder; not cut");
            continue;
        };
        if dry_run::active() {
            dry_run::plan_paths(
                pool,
                Library::Music,
                PlannedKind::CutImage,
                subject,
                &image.image.path,
                &root.join(STAGING_FOLDER).join(&relative),
            )
            .await;
            continue;
        }
        // The folder first, apart from the cut: the staging folders made
        // are kept for the clean-up whatever the cut does.
        let folder = {
            let mut taken = std::mem::take(&mut roots);
            let root = root.to_path_buf();
            let made = tokio::task::spawn_blocking(move || {
                let folder = image_folder(&mut taken, &root, &relative);
                (taken, folder)
            })
            .await;
            match made {
                Ok((taken, folder)) => {
                    roots = taken;
                    folder
                }
                Err(error) => Err(io::Error::other(error)),
            }
        };
        let folder = match folder {
            Ok(folder) => folder,
            Err(error) => {
                tracing::warn!(image = %image.image.path.display(), %error, "cue sheet image not cut");
                continue;
            }
        };
        let split = {
            let image = image.clone();
            tokio::task::spawn_blocking(move || cue_split::split_image(&image, &folder))
                .await
                .unwrap_or_else(|error| Err(cue_split::SplitError::Io(io::Error::other(error))))
        };
        match split {
            Ok(tracks) => {
                tracing::info!(image = %image.image.path.display(), tracks = tracks.len(), "cue sheet image cut into tracks");
                cut.cut.push(CutImage { image, tracks });
            }
            Err(error) => {
                tracing::warn!(image = %image.image.path.display(), %error, "cue sheet image not cut");
            }
        }
    }
    cut.staging = roots.into_iter().map(|staging| staging.path).collect();
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_parser::cue_sheet::CueSheet;

    #[test]
    fn cut_tracks_replace_their_image() {
        let image = CueImage {
            cue: PathBuf::from("/dl/Album/Album.cue"),
            image: FoundFile {
                path: PathBuf::from("/dl/Album/Album.flac"),
                relative_path: "Album/Album.flac".to_owned(),
                size: 1,
                modified: None,
            },
            album: CueSheet::default(),
            tracks: Vec::new(),
        };
        assert_eq!(
            relative_folder(Path::new("/dl"), &image.image.path),
            Some(PathBuf::from("Album"))
        );
        assert_eq!(
            relative_folder(Path::new("/dl/Album"), &image.image.path),
            Some(PathBuf::new())
        );
        assert_eq!(
            relative_folder(Path::new("/elsewhere"), &image.image.path),
            None
        );
        let one = PathBuf::from("/dl/.denkeeper-split-0123/Album/01 - One.flac");
        let cut = CutImages {
            cut: vec![CutImage {
                image,
                tracks: vec![one.clone()],
            }],
            staging: vec![PathBuf::from("/dl/.denkeeper-split-0123")],
        };
        let other = PathBuf::from("/dl/Album/bonus.flac");
        assert_eq!(
            cut.files(vec![PathBuf::from("/dl/Album/Album.flac"), other.clone()]),
            [one.clone(), other.clone()]
        );
        assert_eq!(
            cut.image_of(&one)
                .map(|image| image.image.relative_path.as_str()),
            Some("Album/Album.flac")
        );
        assert!(
            cut.image_of(&other).is_none(),
            "a track not cut from an image has no image"
        );
        assert_eq!(cut.tracks(), [one]);
    }

    /// Images of one folder (`Album.flac` and `Album.wav`, or an image
    /// at the root) get folders of their own; a set's discs share a
    /// staging folder with their names kept (D192).
    #[test]
    fn each_image_gets_a_new_folder() {
        let download = tempfile::tempdir().unwrap();
        let root = download.path();
        let mut roots = Vec::new();
        let flac = image_folder(&mut roots, root, Path::new("Album")).unwrap();
        let wav = image_folder(&mut roots, root, Path::new("Album")).unwrap();
        assert_ne!(flac, wav);
        assert_eq!(roots.len(), 2);
        let one = image_folder(&mut roots, root, Path::new("Set/CD1")).unwrap();
        let two = image_folder(&mut roots, root, Path::new("Set/CD2")).unwrap();
        assert_eq!(one.parent(), two.parent(), "the discs side by side");
        assert!(one.ends_with("Set/CD1"), "{}", one.display());
        let top = image_folder(&mut roots, root, Path::new("")).unwrap();
        let top_again = image_folder(&mut roots, root, Path::new("")).unwrap();
        assert_ne!(top, top_again);
        for staging in &roots {
            let name = staging.path.file_name().unwrap().to_string_lossy();
            assert!(name.starts_with(".denkeeper-split-"), "{name}");
            assert_eq!(staging.path.parent(), Some(root));
        }
    }

    /// The clean-up removes only the folders made, never a link put in
    /// one's place.
    #[tokio::test]
    async fn clean_up_removes_only_what_was_made() {
        let download = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("keep.flac"), b"mine").unwrap();
        let made = cue_split::create_staging_root(download.path()).unwrap();
        std::fs::write(made.join("01 - One.flac"), b"cut").unwrap();
        let replaced = cue_split::create_staging_root(download.path()).unwrap();
        std::fs::remove_dir(&replaced).unwrap();
        std::os::unix::fs::symlink(outside.path(), &replaced).unwrap();
        let cut = CutImages {
            cut: Vec::new(),
            staging: vec![made.clone(), replaced.clone()],
        };
        cut.clean_up().await;
        assert!(
            !made.exists(),
            "a staging folder the import made is removed: {made:?}"
        );
        assert!(
            std::fs::symlink_metadata(&replaced).is_ok(),
            "the link is left"
        );
        assert_eq!(
            std::fs::read(outside.path().join("keep.flac")).unwrap(),
            b"mine"
        );
    }
}
