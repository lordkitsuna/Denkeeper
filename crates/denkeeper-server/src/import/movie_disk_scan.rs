//! `RescanMovie` (Radarr's `DiskScanService.Scan`; D144): a movie's
//! folder read, its file's record dropped when the file is gone, a video
//! file without a record judged as an import of a file already in place,
//! sizes brought up to date.

use std::path::{Path, PathBuf};

use denkeeper_db::movies::{self, NewMovieFile};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_parser::movie_title_parser::{parse_movie_path, parse_movie_title};
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;

use crate::folders::Folders;
use crate::import::file_attributes;
use crate::import::import_decision::Outcome;
use crate::import::import_download::cleaned_folder_name;
use crate::import::media_files::{self, FoundFile, LibraryListing};
use crate::import::movie_extras;
use crate::import::movie_import_decision::{
    MovieFileDecision, MovieImportContext, decide_movie_file, is_movie_sample,
};
use crate::import::movie_import_download::{movie_quality_titles, naming_movie_of};
use crate::media_info::MediaInfos;
use crate::movie_search::movie_release_search::{MovieShared, load_movie, load_versions_in};

/// What a scan changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MovieScanResult {
    pub added: usize,
    pub removed: usize,
    /// Video files the scan refused (not those skipped as fine, D8), as
    /// `relative path (reasons)`.
    pub refused: Vec<String>,
}

/// Why a movie's folder isn't read: the folder above it is missing or
/// empty (an unmounted share?), in Radarr's words.
fn root_problem(movie_folder: &Path) -> Option<String> {
    let root = movie_folder.parent()?;
    if !root.is_dir() {
        return Some(format!(
            "Movie's root folder ({}) doesn't exist.",
            root.display()
        ));
    }
    file_attributes::is_empty(root).then(|| {
        format!(
            "Movie's root folder ({}) is empty. Rescan will not update movies as a failsafe.",
            root.display()
        )
    })
}

/// Scans one movie's folder; its metadata files' images come from
/// `folders`' covers.
///
/// # Errors
/// A database error.
pub async fn scan_movie(
    pool: &PgPool,
    folders: &Folders,
    movie_id: i32,
) -> Result<MovieScanResult, sqlx::Error> {
    let mut result = MovieScanResult::default();
    let Some(loaded) = load_movie(pool, movie_id).await? else {
        return Ok(result);
    };
    if loaded.row.path.is_empty() {
        return Ok(result);
    }
    let folder = PathBuf::from(&loaded.row.path);
    let media = crate::media_settings::media_management(pool).await?;
    let would_create = crate::media_settings::movie_media_management(pool)
        .await?
        .create_empty_movie_folders;
    // Dry run (D178): a missing movie folder is planned, not made.
    let create_empty = would_create && !crate::dry_run::active();
    let listed = {
        let folder = folder.clone();
        let settings = media.clone();
        tokio::task::spawn_blocking(move || {
            if folder.is_dir() {
                return media_files::list_library_video_files(&folder).map(Ok);
            }
            if media_files::is_unreadable_link(&folder) {
                // A linked movie folder out of reach (a mount offline?)
                // isn't gone.
                return Ok(Err(format!(
                    "Movie's folder ({}) is a link that can't be read.",
                    folder.display()
                )));
            }
            if let Some(problem) = root_problem(&folder) {
                return Ok(Err(problem));
            }
            // Radarr's "Create empty movie folders", unless empty folders
            // are being deleted (D93).
            if create_empty && !settings.delete_empty_folders {
                match std::fs::create_dir(&folder) {
                    Ok(()) => {
                        if let Some(permissions) =
                            file_attributes::Permissions::from_settings(&settings)
                        {
                            permissions.apply(&folder);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(folder = %folder.display(), %error, "movie folder not created");
                    }
                }
            }
            // The folder is gone, so is its file.
            Ok(Ok(LibraryListing::default()))
        })
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
    };
    let listing = match listed {
        Ok(Ok(listing)) => listing,
        Ok(Err(problem)) => {
            tracing::warn!(movie_id, "{problem}");
            return Ok(result);
        }
        Err(error) => {
            tracing::warn!(path = %folder.display(), %error, "movie folder unreadable; not scanned");
            return Ok(result);
        }
    };
    if would_create
        && !create_empty
        && !media.delete_empty_folders
        && !tokio::fs::try_exists(&folder).await.unwrap_or(true)
    {
        crate::dry_run::plan_paths(
            pool,
            denkeeper_profiles::Library::Movies,
            crate::dry_run::PlannedKind::CreateFolder,
            &loaded.row.title,
            &folder,
            Path::new(""),
        )
        .await;
    }

    // Radarr's `MediaFileTableCleanupService`: a record whose file is gone
    // goes, reason `MissingFromDisk`.
    let stored = movies::movie_files(pool, Some(&[movie_id]), None).await?;
    // A version's file (D186), recorded or named so, is never the main
    // one: it is left out of what the main file may be chosen from.
    let versions = movies::movie_versions(pool, Some(&[movie_id])).await?;
    // A movie without versions has no version files (D192: one query
    // less per movie of a rescan of every movie).
    let version_files = if versions.is_empty() {
        Vec::new()
    } else {
        movies::movie_version_files(pool, &[movie_id]).await?
    };
    // A recorded file behind a link that can't be read is kept as found.
    let found = listing.into_files_keeping(
        &folder,
        stored
            .iter()
            .chain(version_files.iter().map(|known| &known.file))
            .map(|file| (file.relative_path.as_str(), file.size)),
    );
    for file in &stored {
        match found
            .iter()
            .find(|found| found.relative_path == file.relative_path)
        {
            None => {
                // Read before the delete takes their rows with it.
                let extras = movie_extras::extras_to_recycle(pool, &[file.id]).await?;
                let mut connection = pool.acquire().await?;
                let mut transaction = connection.begin().await?;
                let deleted = movies::delete_movie_files(&mut *transaction, &[file.id]).await? > 0;
                if deleted {
                    crate::import::movie_file_deletion::deleted_history(
                        &mut transaction,
                        &loaded.row.path,
                        file,
                        "MissingFromDisk",
                    )
                    .await?;
                    result.removed += 1;
                }
                transaction.commit().await?;
                // Radarr's `ExtraFileService` on `MovieFileDeletedEvent`:
                // the gone file's extras go to the recycle bin (D146).
                if deleted && !extras.is_empty() {
                    let (bin, movie_folder) = (media.recycle_bin.clone(), folder.clone());
                    crate::blocking::run("recycle movie extras", move || {
                        movie_extras::recycle_movie_extras(&bin, &movie_folder, &extras);
                    })
                    .await;
                }
            }
            // Radarr: a file whose size changed is recorded at its size.
            Some(found) if found.size != file.size => {
                movies::set_movie_file_size(pool, file.id, found.size).await?;
            }
            Some(_) => {}
        }
    }

    let all_found = found.clone();
    // A version's file gone from disk loses its record, as the main's.
    for known in &version_files {
        match found
            .iter()
            .find(|found| found.relative_path == known.file.relative_path)
        {
            None => {
                let mut connection = pool.acquire().await?;
                let mut transaction = connection.begin().await?;
                if movies::delete_movie_version_files(&mut *transaction, &[known.file.id]).await?
                    > 0
                {
                    crate::import::movie_file_deletion::deleted_history_of(
                        &mut transaction,
                        &loaded.row.path,
                        &known.file,
                        "MissingFromDisk",
                        Some(known.version_id),
                    )
                    .await?;
                    result.removed += 1;
                }
                transaction.commit().await?;
            }
            Some(found) if found.size != known.file.size => {
                movies::set_movie_version_file_size(pool, known.file.id, found.size).await?;
            }
            Some(_) => {}
        }
    }
    let found: Vec<FoundFile> = found
        .into_iter()
        .filter(|file| {
            stored
                .iter()
                .any(|known| known.relative_path == file.relative_path)
                || !belongs_to_version(file, &versions, &version_files)
        })
        .collect();
    let unmapped: Vec<FoundFile> = found
        .iter()
        .filter(|file| {
            !stored
                .iter()
                .any(|known| known.relative_path == file.relative_path)
        })
        .cloned()
        .collect();
    if !unmapped.is_empty() {
        // The judge again: the file it held may be gone now.
        let Some(loaded) = load_movie(pool, movie_id).await? else {
            return Ok(result);
        };
        let naming = movies::movie_naming_config(pool).await?;
        let naming_movie = naming_movie_of(pool, &loaded.row).await?;
        let quality_titles = movie_quality_titles(pool).await?;
        let siblings: Vec<PathBuf> = found.iter().map(|file| file.path.clone()).collect();
        // A scan's files are in the library: read with Analyse video
        // files on (D241).
        let media_info = MediaInfos::read(
            unmapped.iter().map(|file| file.path.clone()).collect(),
            &folder,
            media.enable_media_info,
        )
        .await;
        let context = MovieImportContext {
            judge: &loaded.judge,
            movie_path: &folder,
            download: None,
            folder: None,
            grabs: &[],
            history: &loaded.history,
            download_id: None,
            other_video_files: found.iter().filter(|file| !is_movie_sample(file)).count() > 1,
            siblings: &siblings,
            free_space: None,
            minimum_free_space: None,
            working_folders: &[],
            propers: crate::media_settings::propers(&media),
            naming: &naming,
            naming_movie: &naming_movie,
            quality_titles: &quality_titles,
            media_info: &media_info,
        };
        // The folder's only video file is the movie's even when its own
        // name reads as no movie (no year): the folder's name reads it, or
        // else the movie's title and year. Radarr refuses it ("Unable to
        // parse file"), leaving only Manual Import to find it.
        let standing_in = (!context.other_video_files)
            .then(|| folder_reading(&folder, &loaded.row.title, loaded.row.year))
            .flatten();
        let stand_in_context = MovieImportContext {
            folder: standing_in.as_ref(),
            ..context
        };
        let mut approved: Vec<MovieFileDecision> = Vec::new();
        for file in unmapped {
            let own_name_reads = parse_movie_path(&file.path.to_string_lossy()).is_some();
            let decision = if own_name_reads {
                decide_movie_file(&context, file)
            } else {
                decide_movie_file(&stand_in_context, file)
            };
            if let Outcome::Skipped(reasons) = &decision.outcome {
                // Fine that way (D8): a sample, a copy no better.
                tracing::debug!(
                    movie_id,
                    file = %decision.file.relative_path,
                    reasons = %reasons.join("; "),
                    "movie scan skipped a video file"
                );
            } else if let Outcome::Rejected(reasons) = &decision.outcome {
                tracing::info!(
                    movie_id,
                    file = %decision.file.relative_path,
                    reasons = %reasons.join("; "),
                    "movie scan didn't take a video file"
                );
                result.refused.push(format!(
                    "{} ({})",
                    decision.file.relative_path,
                    reasons.join("; ")
                ));
            } else {
                approved.push(decision);
            }
        }
        // Radarr's `ImportApprovedMovie`: the biggest file, then the
        // better quality; one per movie.
        let profile = &loaded.judge.profile;
        approved.sort_by(|a, b| {
            b.file.size.cmp(&a.file.size).then_with(|| {
                profile.compare_qualities(b.quality.quality.id, a.quality.quality.id, false)
            })
        });
        // A movie has one file. One still on disk stays the movie's unless
        // the found file is better: Radarr makes a found file the movie's,
        // but two equal copies would then trade places at every scan.
        let kept = stored.iter().find(|file| {
            found
                .iter()
                .any(|found| found.relative_path == file.relative_path)
        });
        let chosen = approved
            .iter()
            .find(|decision| kept.is_none_or(|old| better_than(profile, decision, old)));
        if let Some(decision) = chosen {
            record_found(pool, &loaded.row.path, movie_id, decision, kept, None).await?;
            result.added += 1;
        } else if let (Some(old), false) = (kept, approved.is_empty()) {
            tracing::info!(
                movie_id,
                kept = %old.relative_path,
                "other video files in the movie's folder; the recorded one kept"
            );
        }
    }

    // A file named for a version becomes the version's when it has none
    // still on disk, or when the found one is better (D186).
    if !versions.is_empty() {
        result.added += adopt_version_files(
            pool,
            &loaded.row,
            versions,
            &all_found,
            &stored,
            &version_files,
        )
        .await?;
    }

    // Radarr's `MovieScannedEvent`: the extras already in the folder.
    if tokio::fs::try_exists(&folder).await.unwrap_or(false) {
        crate::import::movie_extras::import_existing_movie_extras(pool, movie_id, &folder).await?;
        // Radarr's `MetadataService.CreateAfterMovieScan` (D149).
        crate::metadata_files::write_movie(pool, folders, movie_id).await?;
    }

    if media.delete_empty_folders {
        let folder = folder.clone();
        crate::blocking::run("remove empty movie folder", move || {
            file_attributes::remove_empty_series_folder(&folder);
        })
        .await;
    }
    tracing::info!(
        movie_id,
        added = result.added,
        removed = result.removed,
        "movie scanned"
    );
    Ok(result)
}

/// What a movie folder's name reads, as Manual Import reads it, or else
/// the movie's own title and year: the reading a file whose own name
/// reads nothing stands on.
fn folder_reading(folder: &Path, title: &str, year: i32) -> Option<ParsedMovieInfo> {
    folder
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| parse_movie_title(&cleaned_folder_name(name), true))
        .or_else(|| parse_movie_title(&format!("{title} ({year})"), false))
}

/// Whether a found file is one of the movie's versions': recorded as
/// one, or named with a version's ending.
pub(crate) fn belongs_to_version(
    file: &FoundFile,
    versions: &[movies::MovieVersionRow],
    version_files: &[movies::MovieVersionFile],
) -> bool {
    if version_files
        .iter()
        .any(|known| known.file.relative_path == file.relative_path)
    {
        return true;
    }
    let names: Vec<&str> = versions
        .iter()
        .map(|version| version.name.as_str())
        .collect();
    file.path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| denkeeper_organizer::versions::version_in_stem(stem, &names))
        .is_some()
}

/// The scan's step for extra versions: each version's unrecorded files
/// (named with its ending) judged by the version's judge, the best
/// recorded as the version's file. `main` and `recorded` are the main
/// file's and the versions' records as the scan found them. Returns how
/// many were recorded.
async fn adopt_version_files(
    pool: &PgPool,
    movie: &movies::MovieRow,
    versions: Vec<movies::MovieVersionRow>,
    found: &[FoundFile],
    main: &[movies::MovieFileRow],
    recorded: &[movies::MovieVersionFile],
) -> Result<usize, sqlx::Error> {
    let names: Vec<&str> = versions
        .iter()
        .map(|version| version.name.as_str())
        .collect();
    let mut wanted: Vec<(i32, Vec<FoundFile>)> = Vec::new();
    for version in &versions {
        let candidates: Vec<FoundFile> = found
            .iter()
            .filter(|file| {
                !main
                    .iter()
                    .any(|known| known.relative_path == file.relative_path)
                    && !recorded
                        .iter()
                        .any(|known| known.file.relative_path == file.relative_path)
                    && file
                        .path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .and_then(|stem| {
                            denkeeper_organizer::versions::version_in_stem(stem, &names)
                        })
                        == Some(version.name.as_str())
            })
            .cloned()
            .collect();
        if !candidates.is_empty() {
            wanted.push((version.id, candidates));
        }
    }
    if wanted.is_empty() {
        return Ok(0);
    }
    let media = crate::media_settings::media_management(pool).await?;
    let naming = movies::movie_naming_config(pool).await?;
    let naming_movie = naming_movie_of(pool, movie).await?;
    let quality_titles = movie_quality_titles(pool).await?;
    let siblings: Vec<PathBuf> = found.iter().map(|file| file.path.clone()).collect();
    let folder = PathBuf::from(&movie.path);
    // The judges of the versions with files to judge, from one read of
    // the shared parts and of the movie (D192).
    let judged: Vec<movies::MovieVersionRow> = versions
        .into_iter()
        .filter(|version| wanted.iter().any(|(id, _)| *id == version.id))
        .collect();
    let shared = MovieShared::load(pool).await?;
    let judges = load_versions_in(pool, movie.id, judged, &shared).await?;
    let mut added = 0;
    for loaded in judges {
        let Some(version) = &loaded.version else {
            continue;
        };
        let Some(at) = wanted.iter().position(|(id, _)| *id == version.id) else {
            continue;
        };
        let (_, candidates) = wanted.swap_remove(at);
        let media_info = MediaInfos::read(
            candidates.iter().map(|file| file.path.clone()).collect(),
            &folder,
            media.enable_media_info,
        )
        .await;
        let context = MovieImportContext {
            judge: &loaded.judge,
            movie_path: &folder,
            download: None,
            folder: None,
            grabs: &[],
            history: &loaded.history,
            download_id: None,
            other_video_files: false,
            siblings: &siblings,
            free_space: None,
            minimum_free_space: None,
            working_folders: &[],
            propers: crate::media_settings::propers(&media),
            naming: &naming,
            naming_movie: &naming_movie,
            quality_titles: &quality_titles,
            media_info: &media_info,
        };
        let mut approved: Vec<MovieFileDecision> = candidates
            .into_iter()
            .map(|file| decide_movie_file(&context, file))
            .filter(|decision| decision.outcome == Outcome::Approved)
            .collect();
        let profile = &loaded.judge.profile;
        approved.sort_by(|a, b| {
            b.file.size.cmp(&a.file.size).then_with(|| {
                profile.compare_qualities(b.quality.quality.id, a.quality.quality.id, false)
            })
        });
        let kept = recorded
            .iter()
            .filter(|known| known.version_id == version.id)
            .map(|known| &known.file)
            .find(|file| {
                found
                    .iter()
                    .any(|found| found.relative_path == file.relative_path)
            });
        let chosen = approved
            .iter()
            .find(|decision| kept.is_none_or(|old| better_than(profile, decision, old)));
        if let Some(decision) = chosen {
            record_found(
                pool,
                &movie.path,
                movie.id,
                decision,
                kept,
                Some(version.id),
            )
            .await?;
            added += 1;
        }
    }
    Ok(added)
}

/// Whether a found file's quality is above the recorded file's: by the
/// profile's order, then the revision.
fn better_than(
    profile: &denkeeper_profiles::QualityProfile,
    decision: &MovieFileDecision,
    old: &movies::MovieFileRow,
) -> bool {
    let revision = decision.quality.revision;
    profile
        .compare_qualities(decision.quality.quality.id, old.quality_id, false)
        .then_with(|| {
            (revision.version, revision.real).cmp(&(
                i32::from(old.revision_version),
                i32::from(old.revision_real),
            ))
        })
        .is_gt()
}

/// A file found in place becomes the movie's (Radarr's `ImportApprovedMovie`
/// with `newDownload` false: no history, the file isn't moved). A file
/// it `replaces` is forgotten in the same transaction, with Radarr's
/// `ManualOverride` history; it stays on disk.
async fn record_found(
    pool: &PgPool,
    movie_path: &str,
    movie_id: i32,
    decision: &MovieFileDecision,
    replaces: Option<&movies::MovieFileRow>,
    version: Option<i32>,
) -> Result<(), sqlx::Error> {
    let revision = decision.quality.revision;
    // Radarr's `GetOriginalFilePath` without a folder reading: relative to
    // the folder above the file's folder.
    let original_file_path = decision
        .file
        .path
        .parent()
        .and_then(Path::parent)
        .and_then(|grandparent| decision.file.path.strip_prefix(grandparent).ok())
        .map(|relative| relative.to_string_lossy().into_owned());
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    if let Some(old) = replaces {
        let gone = match version {
            None => movies::delete_movie_files(&mut *transaction, &[old.id]).await?,
            Some(_) => movies::delete_movie_version_files(&mut *transaction, &[old.id]).await?,
        };
        if gone > 0 {
            crate::import::movie_file_deletion::deleted_history_of(
                &mut transaction,
                movie_path,
                old,
                "ManualOverride",
                version,
            )
            .await?;
        }
    }
    let file = NewMovieFile {
        movie_id,
        relative_path: decision.file.relative_path.clone(),
        size: decision.file.size,
        scene_name: decision.scene_name.clone(),
        release_group: decision.release_group.clone(),
        edition: decision.edition.clone(),
        original_file_path,
        indexer_flags: decision.indexer_flags,
        indexer: decision.indexer.clone(),
        quality_id: decision.quality.quality.id,
        revision_version: i16::try_from(revision.version).unwrap_or(1),
        revision_real: i16::try_from(revision.real).unwrap_or(0),
        revision_is_repack: revision.is_repack,
        languages: decision.languages.clone(),
        media_info: decision.stored_media_info(),
    };
    match version {
        None => file.insert(&mut transaction).await?,
        Some(version) => {
            movies::insert_movie_version_file(&mut transaction, version, &file).await?
        }
    };
    transaction.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_empty_root_folder_stops_the_scan() {
        let root = tempfile::tempdir().expect("temporary folder");
        let movie = root.path().join("Some Movie (2021)");
        let gone = root.path().join("gone").join("Some Movie (2021)");
        assert!(
            root_problem(&gone).is_some_and(|problem| problem.ends_with("doesn't exist.")),
            "missing"
        );
        assert!(
            root_problem(&movie).is_some_and(|problem| problem.contains("is empty")),
            "empty: likely an unmounted share"
        );
        std::fs::create_dir(root.path().join("Other Movie (2020)")).expect("folder");
        assert_eq!(root_problem(&movie), None);
    }
}
