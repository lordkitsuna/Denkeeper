//! Extra files already in a series folder (upstream's
//! `ExistingExtraFileService` and its three importers; D87): after a disk
//! scan, Kodi's files, subtitles and other files beside the series'
//! episode files get rows, and rows whose file is gone are forgotten.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use denkeeper_db::library::{self, NewExtraFile};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::episode_match::match_episodes;
use denkeeper_parser::language_parser::{parse_language_tags, parse_subtitle_language};
use denkeeper_parser::title_parser::parse_path;

use crate::import::extra_files::{SUBTITLE_EXTENSIONS, extension_of};
use crate::import::media_files::list_other_files;
use crate::metadata_files::kodi::{self, FoundMetadata};
use crate::metadata_files::other_consumers;

/// Upstream reads no `.nfo` over 10 MB when looking for Kodi's tags.
const LARGEST_NFO: u64 = 10 * 1024 * 1024;

/// What a look at the series folder changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExistingExtras {
    pub added: usize,
    pub forgotten: usize,
}

/// A file not known yet, as its name and contents show it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Candidate {
    /// A consumer's file: its class name and what it is.
    Metadata(&'static str, FoundMetadata),
    Subtitle,
    Other,
}

/// The folder's other files, and what each one not known yet is.
struct Look {
    on_disk: Vec<String>,
    candidates: Vec<(String, Candidate)>,
}

/// Blocking: [`Look`] at the series folder.
fn look(folder: &Path, known: &BTreeSet<String>) -> std::io::Result<Look> {
    let on_disk = list_other_files(folder)?;
    let candidates = on_disk
        .iter()
        .filter(|relative| !known.contains(*relative))
        .filter_map(|relative| {
            let path = folder.join(relative);
            let name = path.file_name()?.to_string_lossy().into_owned();
            let extension = extension_of(&path);
            if extension.is_empty() {
                return None;
            }
            let subtitle = SUBTITLE_EXTENSIONS.contains(&extension.to_lowercase().as_str());
            if !subtitle {
                if let Some(found) = kodi::find_metadata_file(&name, || is_kodi_nfo(&path)) {
                    return Some((relative.clone(), Candidate::Metadata(kodi::CONSUMER, found)));
                }
                if let Some((consumer, found)) =
                    other_consumers::find_metadata_file(relative, || xml_root(&path))
                {
                    return Some((relative.clone(), Candidate::Metadata(consumer, found)));
                }
            }
            let kind = if subtitle {
                Candidate::Subtitle
            } else {
                Candidate::Other
            };
            Some((relative.clone(), kind))
        })
        .collect();
    Ok(Look {
        on_disk,
        candidates,
    })
}

/// An `.xml`'s root element, read up to the same 10 MB.
pub(crate) fn xml_root(path: &Path) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > LARGEST_NFO {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    other_consumers::xml_root_name(&text).map(str::to_owned)
}

/// Blocking: the file is at most 10 MB and holds one of Kodi's root tags.
pub(crate) fn is_kodi_nfo(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.len() <= LARGEST_NFO)
        && std::fs::read_to_string(path).is_ok_and(|text| kodi::holds_kodi_tags(&text))
}

/// What tells the side files of a series' extra versions (D186) from the
/// main files': the recorded version files' names without their
/// extension, and each version's ` - {name}` ending, lowercase.
#[derive(Debug, Default)]
struct VersionNames {
    stems: Vec<String>,
    endings: Vec<String>,
}

impl VersionNames {
    async fn load(pool: &PgPool, series_id: i32) -> Result<Self, sqlx::Error> {
        let versions = library::series_versions(pool, Some(&[series_id])).await?;
        if versions.is_empty() {
            return Ok(Self::default());
        }
        let stems = library::episode_version_files(pool, series_id, None)
            .await?
            .iter()
            .filter_map(|file| {
                let stem = Path::new(&file.relative_path).file_stem()?;
                Some(stem.to_string_lossy().into_owned())
            })
            .collect();
        let endings = versions
            .iter()
            .map(|version| format!(" - {}", version.name.to_lowercase()))
            .collect();
        Ok(Self { stems, endings })
    }

    /// The file (relative to the series folder) is a version's side file:
    /// its name is a recorded version file's followed by `.` or `-`
    /// (`.en.srt`, `.nfo`, `-thumb.jpg`), or carries a version's ending
    /// before a `.` or `-thumb`.
    fn holds(&self, relative: &str) -> bool {
        let Some(name) = Path::new(relative)
            .file_name()
            .map(|name| name.to_string_lossy())
        else {
            return false;
        };
        let beside = |rest: &str| rest.starts_with('.') || rest.starts_with('-');
        if self
            .stems
            .iter()
            .any(|stem| name.strip_prefix(stem.as_str()).is_some_and(beside))
        {
            return true;
        }
        let lower = name.to_lowercase();
        self.endings.iter().any(|ending| {
            lower.match_indices(ending.as_str()).any(|(at, _)| {
                let rest = &lower[at + ending.len()..];
                rest.starts_with('.') || rest.starts_with("-thumb")
            })
        })
    }
}

/// Upstream's `ImportExtraFiles` after a scan: forgets rows whose file is
/// gone, then adds rows for Kodi's files, subtitles and other files whose
/// name points at episodes that share one episode file.
///
/// # Errors
/// The database's.
pub async fn import_existing_extras(
    pool: &PgPool,
    series_id: i32,
    series_path: &Path,
) -> Result<ExistingExtras, sqlx::Error> {
    let mut result = ExistingExtras::default();
    let stored = library::series_extra_files(pool, series_id).await?;
    let known: BTreeSet<String> = stored
        .iter()
        .map(|extra| extra.relative_path.clone())
        .collect();
    let folder = series_path.to_path_buf();
    let looked = tokio::task::spawn_blocking(move || look(&folder, &known))
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)));
    let Look {
        on_disk,
        candidates,
    } = match looked {
        Ok(looked) => looked,
        Err(error) => {
            tracing::warn!(path = %series_path.display(), %error, "series folder unreadable; extra files not scanned");
            return Ok(result);
        }
    };

    let on_disk: BTreeSet<String> = on_disk.into_iter().collect();
    // Files beside a version's file are its, not the main file's: matched
    // by episode they'd follow the main file's upgrades and renames, so
    // they get no row and a row an earlier scan gave one is forgotten
    // (the file stays; D192).
    let versions = VersionNames::load(pool, series_id).await?;
    let gone: Vec<i32> = stored
        .iter()
        .filter(|extra| {
            !on_disk.contains(&extra.relative_path) || versions.holds(&extra.relative_path)
        })
        .map(|extra| extra.id)
        .collect();
    if !gone.is_empty() {
        library::delete_extra_files(pool, &gone).await?;
        result.forgotten = gone.len();
    }
    let candidates: Vec<(String, Candidate)> = candidates
        .into_iter()
        .filter(|(relative, _)| !versions.holds(relative))
        .collect();
    if candidates.is_empty() {
        return Ok(result);
    }

    let Some(series_library) = library::series_library(pool, series_id).await? else {
        return Ok(result);
    };
    let file_of: HashMap<i32, i32> = library::series_files(pool, series_id)
        .await?
        .into_iter()
        .flat_map(|file| {
            file.episode_ids
                .into_iter()
                .map(move |episode| (episode, file.id))
        })
        .collect();
    // The one episode file the name's episodes share, and their season.
    let episode_file = |relative: &str| -> Option<(i32, Option<i32>)> {
        let path = PathBuf::from(series_path).join(relative);
        let parsed = parse_path(&path.to_string_lossy())?;
        let matched = match_episodes(&series_library, &parsed);
        let ids = matched.episode_ids();
        if ids.is_empty() || matched.is_ambiguous() {
            return None;
        }
        let files: BTreeSet<Option<i32>> = ids.iter().map(|id| file_of.get(id).copied()).collect();
        match files.into_iter().collect::<Vec<_>>().as_slice() {
            [Some(file)] => Some((*file, parsed.season_numbers.first().copied())),
            _ => None,
        }
    };

    for (relative, candidate) in candidates {
        let extension = extension_of(Path::new(&relative));
        let mut row = NewExtraFile {
            series_id,
            relative_path: relative.clone(),
            extension,
            ..NewExtraFile::default()
        };
        match candidate {
            Candidate::Metadata(consumer, found) => {
                let metadata_type = match found {
                    FoundMetadata::SeriesImage => "SeriesImage",
                    FoundMetadata::SeasonImage(season) => {
                        row.season_number = Some(season);
                        "SeasonImage"
                    }
                    FoundMetadata::EpisodeImage => "EpisodeImage",
                    FoundMetadata::SeriesMetadata => "SeriesMetadata",
                    FoundMetadata::EpisodeMetadata => "EpisodeMetadata",
                };
                if matches!(
                    found,
                    FoundMetadata::EpisodeImage | FoundMetadata::EpisodeMetadata
                ) {
                    let Some((file, season)) = episode_file(&relative) else {
                        tracing::debug!(file = %relative, "metadata file matches no episode file");
                        continue;
                    };
                    row.episode_file_id = Some(file);
                    row.season_number = season;
                }
                row.kind = "metadata".to_owned();
                row.consumer = Some(consumer.to_owned());
                row.metadata_type = Some(metadata_type.to_owned());
            }
            Candidate::Subtitle | Candidate::Other => {
                let Some((file, season)) = episode_file(&relative) else {
                    tracing::debug!(file = %relative, "extra file matches no episode file");
                    continue;
                };
                row.episode_file_id = Some(file);
                row.season_number = season;
                if candidate == Candidate::Subtitle {
                    row.kind = "subtitle".to_owned();
                    row.language_id = Some(parse_subtitle_language(&relative).id);
                    row.language_tags = parse_language_tags(&relative);
                } else {
                    row.kind = "other".to_owned();
                }
            }
        }
        library::upsert_extra_file(pool, &row).await?;
        result.added += 1;
    }
    tracing::info!(
        series_id,
        added = result.added,
        forgotten = result.forgotten,
        "existing extra files scanned"
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_versions_side_files_are_told_from_the_main_files() {
        let versions = VersionNames {
            stems: vec!["Show - S01E01 - Pilot - 4K".to_owned()],
            endings: vec![" - 4k".to_owned(), " - dub".to_owned()],
        };
        for side in [
            "Season 1/Show - S01E01 - Pilot - 4K.en.srt",
            "Season 1/Show - S01E01 - Pilot - 4K.nfo",
            "Season 1/Show - S01E01 - Pilot - 4K-thumb.jpg",
            "Season 1/metadata/Show - S01E01 - Pilot - 4K.jpg",
            "Season 1/Show - S01E02 - Next - Dub.de.forced.srt",
            "Season 1/Show - S01E02 - Next - 4K-thumb.png",
        ] {
            assert!(versions.holds(side), "{side} is a version's");
        }
        for main in [
            "Season 1/Show - S01E01 - Pilot.en.srt",
            "Season 1/Show - S01E01 - Pilot.nfo",
            "Season 1/Show - S01E01 - Pilot-thumb.jpg",
            "Season 1/Show - S01E02 - Dubbed Story.en.srt",
            "Season 1/Show - S01E03 - 4K Remaster Notes.txt",
            "folder.jpg",
        ] {
            assert!(!versions.holds(main), "{main} is the main file's");
        }
        assert!(
            !VersionNames::default().holds("Season 1/Show - S01E01 - Pilot - 4K.en.srt"),
            "a series without versions"
        );
    }
}
