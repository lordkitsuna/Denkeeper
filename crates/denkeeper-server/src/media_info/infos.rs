//! [`MediaInfos`]: the media info of the files about to be judged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::media_info::model::MediaInfoModel;
use crate::media_info::probe;

/// Media info by file path; empty without ffprobe.
#[derive(Debug, Default)]
pub struct MediaInfos(HashMap<PathBuf, MediaInfoModel>);

impl MediaInfos {
    /// Reads each of `paths` with ffprobe, as upstream's `Augment` does
    /// before judging: always for a new file, and for one already in
    /// `library_folder` only when `analyse_existing` (Analyse video
    /// files) is on. Files read one at a time.
    pub async fn read(paths: Vec<PathBuf>, library_folder: &Path, analyse_existing: bool) -> Self {
        let mut found = HashMap::new();
        if probe::program().is_none() {
            return Self(found);
        }
        for path in paths {
            if !analyse_existing && path.starts_with(library_folder) {
                continue;
            }
            if let Some(read) = probe::read(&path).await {
                found.insert(path, read);
            }
        }
        Self(found)
    }

    /// `path`'s media info, when it was read.
    #[must_use]
    pub fn get(&self, path: &Path) -> Option<&MediaInfoModel> {
        self.0.get(path)
    }

    /// For a test: `media` as `path`'s.
    #[must_use]
    pub fn with(mut self, path: PathBuf, media: MediaInfoModel) -> Self {
        self.0.insert(path, media);
        self
    }
}
