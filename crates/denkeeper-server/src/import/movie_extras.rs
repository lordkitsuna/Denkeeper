//! A movie file's extra files (Radarr's `ExtraService`, `SubtitleService`,
//! `OtherExtraService` and the existing extra file importers; D146):
//! subtitles and the other files the media management settings name,
//! imported with the movie file and named after it, moved with it on a
//! rename, recycled with it, and found in the movie's folder by a scan,
//! with the metadata consumers' files (D150).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use denkeeper_db::movies::{self, MovieExtraFile, NewMovieExtraFile};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_parser::language_parser::parse_language_tags;
use denkeeper_parser::movie_language::{MovieIsoLanguage, MovieLanguage};
use denkeeper_parser::movie_language_parser::{
    parse_movie_basic_subtitle, parse_movie_subtitle_language,
    parse_movie_subtitle_language_information,
};
use denkeeper_parser::movie_title_parser::parse_movie_path;
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;

use crate::import::extra_files::{
    SUBTITLE_EXTENSIONS, extension_of, list_files, stem_of, target_relative, wanted_extensions,
};
use crate::import::media_files::{is_sample, is_video, list_other_files};
use crate::import::recycle_bin;
use crate::import::transfer::{self, Mode};
use crate::metadata_files::movie_consumers::{MOVIE_IMAGE, find_movie_metadata_file};

/// What an imported movie file brings to its extras.
#[derive(Debug, Clone)]
pub struct MovieExtrasSource {
    pub movie_id: i32,
    pub movie_path: PathBuf,
    pub movie_file_id: i32,
    /// The movie file's new path, relative to the movie folder.
    pub movie_relative_path: String,
    /// Where the video came from.
    pub source_video: PathBuf,
    /// Look in subfolders too: the video came from a folder of its own.
    pub recursive: bool,
    /// The source stays (a torrent seeding): extras are copied
    /// (hardlinked when hardlinks are on) instead of moved.
    pub read_only: bool,
    pub copy_using_hardlinks: bool,
}

/// One extra to bring in: its source and the row it will have.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Planned {
    source: PathBuf,
    row: NewMovieExtraFile,
}

fn is_subtitle(extension: &str) -> bool {
    SUBTITLE_EXTENSIONS.contains(&extension.to_lowercase().as_str())
}

/// Radarr's match: the name starts with the video's, or it names the
/// video's movie and year.
fn matches_video(file: &Path, video_stem: &str, info: Option<&ParsedMovieInfo>) -> bool {
    if stem_of(file)
        .to_lowercase()
        .starts_with(&video_stem.to_lowercase())
    {
        return true;
    }
    let Some(info) = info else {
        return false;
    };
    parse_movie_path(&file.to_string_lossy()).is_some_and(|parsed| {
        parsed.movie_titles.first() == info.movie_titles.first() && parsed.year == info.year
    })
}

/// Radarr's subtitle suffix: `.{title}[ - copy]` or `.{copy}`, the
/// language's two-letter code, the tags.
fn subtitle_suffix(
    language_id: i32,
    copy: i32,
    tags: &[String],
    multiple: bool,
    title: Option<&str>,
) -> String {
    let mut suffix = String::new();
    if let Some(title) = title {
        suffix.push('.');
        suffix.push_str(title);
        if multiple {
            suffix.push_str(&format!(" - {copy}"));
        }
    } else if multiple {
        suffix.push_str(&format!(".{copy}"));
    }
    if language_id != MovieLanguage::UNKNOWN.id
        && let Some(iso) = MovieLanguage::by_id(language_id).and_then(MovieIsoLanguage::get)
    {
        suffix.push('.');
        suffix.push_str(iso.two_letter_code);
    }
    if !tags.is_empty() {
        suffix.push('.');
        suffix.push_str(&tags.join("."));
    }
    suffix
}

/// Blocking: what to import, by Radarr's rules.
fn plan(source: &MovieExtrasSource, wanted: &[String]) -> Vec<Planned> {
    let Some(folder) = source.source_video.parent() else {
        return Vec::new();
    };
    let video_stem = stem_of(&source.source_video);
    let info = parse_movie_path(&source.source_video.to_string_lossy());
    let mut subtitles = Vec::new();
    let mut others = Vec::new();
    for file in list_files(folder, source.recursive) {
        if file == source.source_video {
            continue;
        }
        let extension = extension_of(&file);
        if !wanted.contains(&extension) {
            continue;
        }
        if is_subtitle(&extension) {
            subtitles.push(file);
        } else {
            others.push(file);
        }
    }
    let base = |kind: &str, extension: String, relative_path: String| NewMovieExtraFile {
        movie_id: source.movie_id,
        movie_file_id: Some(source.movie_file_id),
        kind: kind.to_owned(),
        relative_path,
        extension,
        ..NewMovieExtraFile::default()
    };
    let mut planned = Vec::new();

    let mut matched: Vec<PathBuf> = subtitles
        .iter()
        .filter(|file| matches_video(file, &video_stem, info.as_ref()))
        .cloned()
        .collect();
    // Radarr: any subtitle when the movie is the folder's only video.
    if matched.is_empty() && !subtitles.is_empty() {
        let videos: Vec<PathBuf> = list_files(folder, true)
            .into_iter()
            .filter(|file| is_video(file))
            .collect();
        if videos.len() <= 2 {
            let real = videos
                .iter()
                .filter(|file| !is_sample(&file.to_string_lossy(), false))
                .count();
            if real == 1 {
                tracing::warn!(video = %source.source_video.display(), "importing every subtitle file of the folder for its only movie");
                matched.clone_from(&subtitles);
            }
        }
    }
    let mut groups: BTreeMap<(i32, Vec<String>, String), Vec<PathBuf>> = BTreeMap::new();
    for file in matched {
        let name = file.to_string_lossy().into_owned();
        let language = parse_movie_subtitle_language(&name);
        let tags = parse_language_tags(&name);
        groups
            .entry((language.id, tags, extension_of(&file)))
            .or_default()
            .push(file);
    }
    for ((language_id, tags, extension), files) in groups {
        let multiple = files.len() > 1;
        for (index, file) in files.into_iter().enumerate() {
            let copy = if multiple {
                i32::try_from(index + 1).unwrap_or(i32::MAX)
            } else {
                0
            };
            let suffix = subtitle_suffix(language_id, copy, &tags, multiple, None);
            let relative = target_relative(&source.movie_relative_path, &suffix, &extension);
            let mut row = base("subtitle", extension.clone(), relative);
            row.language_id = Some(language_id);
            row.language_tags.clone_from(&tags);
            row.copy = copy;
            planned.push(Planned { source: file, row });
        }
    }

    let mut has_nfo = false;
    let matched_others: Vec<PathBuf> = others
        .into_iter()
        .filter(|file| {
            if extension_of(file).eq_ignore_ascii_case(".nfo") {
                if has_nfo {
                    return false;
                }
                has_nfo = true;
            }
            matches_video(file, &video_stem, info.as_ref())
        })
        .collect();
    // Radarr names every other extra after the movie file alone, so a
    // second of one extension would replace the first; it gets a copy
    // number instead (D146).
    let mut taken: BTreeMap<String, i32> = BTreeMap::new();
    for file in matched_others {
        let extension = extension_of(&file);
        let count = taken.entry(extension.to_lowercase()).or_insert(0);
        let copy = *count;
        *count += 1;
        let suffix = if copy > 0 {
            format!(".{copy}")
        } else {
            String::new()
        };
        let relative = target_relative(&source.movie_relative_path, &suffix, &extension);
        if relative == source.movie_relative_path {
            continue;
        }
        let mut row = base("other", extension, relative);
        row.copy = copy;
        planned.push(Planned { source: file, row });
    }
    planned
}

/// Imports the extras of a movie file just imported (Radarr's
/// `ExtraService.ImportMovie`), when the media management settings ask
/// for them. A file that can't be brought in is logged and left; the
/// number imported.
///
/// # Errors
/// The database's.
pub async fn import_movie_extras(
    pool: &PgPool,
    source: MovieExtrasSource,
) -> Result<usize, sqlx::Error> {
    let media = crate::media_settings::media_management(pool).await?;
    if !media.import_extra_files {
        return Ok(0);
    }
    let wanted = wanted_extensions(&media.extra_file_extensions);
    if wanted.is_empty() {
        return Ok(0);
    }
    let mode = if !source.read_only {
        Mode::Move
    } else if source.copy_using_hardlinks {
        Mode::HardlinkOrCopy
    } else {
        Mode::Copy
    };
    let placed = tokio::task::spawn_blocking(move || {
        plan(&source, &wanted)
            .into_iter()
            .filter(|planned| {
                let destination = source.movie_path.join(&planned.row.relative_path);
                let moved = transfer::place(&planned.source, &destination, mode).and_then(
                    |temporary| transfer::finish(&temporary, &destination, &planned.source, mode),
                );
                if let Err(error) = &moved {
                    tracing::warn!(file = %planned.source.display(), %error, "extra file not imported");
                }
                moved.is_ok()
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for planned in &placed {
        movies::upsert_movie_extra_file(pool, &planned.row).await?;
        tracing::info!(file = %planned.row.relative_path, kind = %planned.row.kind, "movie extra file imported");
    }
    Ok(placed.len())
}

/// Blocking: extras of a movie file being replaced or deleted go to the
/// recycle bin with it (Radarr's `MovieFileDeletedEvent` handler).
pub fn recycle_movie_extras(bin: &str, movie_path: &Path, extras: &[MovieExtraFile]) {
    if crate::dry_run::active() {
        return;
    }
    for extra in extras {
        let path = movie_path.join(&extra.relative_path);
        if !path.is_file() {
            continue;
        }
        let subfolder = recycle_bin::subfolder(movie_path, &extra.relative_path);
        if let Err(error) = recycle_bin::recycle_file(bin, &path, &subfolder) {
            tracing::warn!(path = %path.display(), %error, "movie extra file not deleted");
        }
    }
}

/// The extras of these movie files, to recycle with them; their rows go
/// with the files' rows.
///
/// # Errors
/// The database's.
pub async fn extras_to_recycle(
    pool: &PgPool,
    movie_file_ids: &[i32],
) -> Result<Vec<MovieExtraFile>, sqlx::Error> {
    if movie_file_ids.is_empty() {
        return Ok(Vec::new());
    }
    movies::movie_files_extras(pool, movie_file_ids).await
}

/// Radarr's `MoveFilesAfterRename`: the movie file's subtitles and other
/// extras follow its new name. Subtitles keep their language, tags,
/// title and copy. The number moved.
///
/// # Errors
/// The database's.
pub async fn move_movie_extras_after_rename(
    pool: &PgPool,
    movie_path: &Path,
    movie_file_id: i32,
    movie_relative_path: &str,
) -> Result<usize, sqlx::Error> {
    let extras: Vec<MovieExtraFile> = movies::movie_files_extras(pool, &[movie_file_id])
        .await?
        .into_iter()
        .filter(|extra| extra.kind != "metadata")
        .collect();
    if extras.is_empty() {
        return Ok(0);
    }
    let moves = rename_plan(&extras, movie_relative_path);
    let root = movie_path.to_path_buf();
    let done = tokio::task::spawn_blocking(move || {
        moves
            .into_iter()
            .filter(|(extra, relative, _)| {
                if *relative == extra.relative_path {
                    return false;
                }
                let (from, to) = (root.join(&extra.relative_path), root.join(relative));
                let moved = to
                    .parent()
                    .map_or(Ok(()), fs::create_dir_all)
                    .and_then(|()| fs::rename(&from, &to));
                if let Err(error) = &moved {
                    tracing::warn!(from = %from.display(), %error, "unable to move movie extra file after rename");
                }
                moved.is_ok()
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for (extra, relative, copy) in &done {
        movies::move_movie_extra_file(pool, extra.id, relative, *copy).await?;
    }
    Ok(done.len())
}

/// What sets subtitles apart (Radarr's `AggregateString`): language,
/// title, tags, extension.
type SubtitleKey = (Option<i32>, Option<String>, Vec<String>, String);

/// Each extra's new path and copy after a rename.
fn rename_plan(
    extras: &[MovieExtraFile],
    movie_relative_path: &str,
) -> Vec<(MovieExtraFile, String, i32)> {
    let mut moves = Vec::new();
    let mut groups: BTreeMap<SubtitleKey, Vec<&MovieExtraFile>> = BTreeMap::new();
    for extra in extras.iter().filter(|extra| extra.kind == "subtitle") {
        groups
            .entry((
                extra.language_id,
                extra.title.clone(),
                extra.language_tags.clone(),
                extra.extension.clone(),
            ))
            .or_default()
            .push(extra);
    }
    for ((language_id, title, tags, extension), mut group) in groups {
        let multiple = group.len() > 1;
        group.sort_by_key(|extra| std::cmp::Reverse(extra.copy));
        let mut next = group.first().map_or(0, |extra| extra.copy);
        for extra in group {
            let mut copy = extra.copy;
            if multiple && copy == 0 {
                next += 1;
                copy = next;
            }
            let suffix = subtitle_suffix(
                language_id.unwrap_or(MovieLanguage::UNKNOWN.id),
                copy,
                &tags,
                multiple,
                title.as_deref(),
            );
            moves.push((
                extra.clone(),
                target_relative(movie_relative_path, &suffix, &extension),
                copy,
            ));
        }
    }
    for extra in extras.iter().filter(|extra| extra.kind == "other") {
        let suffix = if extra.copy > 0 {
            format!(".{}", extra.copy)
        } else {
            String::new()
        };
        moves.push((
            extra.clone(),
            target_relative(movie_relative_path, &suffix, &extra.extension),
            extra.copy,
        ));
    }
    moves
}

/// Radarr's `CleanSubtitleTitleInfo`: a title the movie file's own name
/// holds isn't the subtitle's, nor are tags it holds.
fn subtitle_info(relative: &str, movie_file_stem: &str) -> (i32, Vec<String>, Option<String>, i32) {
    let mut info = parse_movie_subtitle_language_information(relative);
    let stem = movie_file_stem.to_lowercase();
    if info.title_first
        && info
            .raw_title
            .as_deref()
            .is_some_and(|raw| stem.contains(&raw.to_lowercase()))
    {
        info = parse_movie_basic_subtitle(relative);
    }
    let tags = info
        .language_tags
        .into_iter()
        .filter(|tag| !stem.contains(&tag.to_lowercase()))
        .collect();
    (info.language.id, tags, info.title, info.copy)
}

/// Whether an extra file (relative to the movie's folder) goes with one
/// of the movie's extra versions' files (D192): its name starts with a
/// version file's name before that file's extension (`version_stems`),
/// or a part of it up to a dot ends with a version's ` - {name}`
/// (`Movie - 4K.en.srt`), ignoring case.
fn is_version_extra(relative: &str, version_stems: &[String], names: &[&str]) -> bool {
    let name = relative.rsplit('/').next().unwrap_or(relative);
    let lower = name.to_lowercase();
    if version_stems
        .iter()
        .any(|stem| lower.starts_with(&format!("{}.", stem.to_lowercase())))
    {
        return true;
    }
    name.match_indices('.').any(|(dot, _)| {
        denkeeper_organizer::versions::version_in_stem(&name[..dot], names).is_some()
    })
}

/// What a look at the movie's folder changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExistingMovieExtras {
    pub added: usize,
    pub forgotten: usize,
}

/// Radarr's existing extra file importers after a scan: forgets rows whose
/// file is gone, then records the metadata consumers' files (Radarr's
/// `ExistingMetadataImporter`, first; D150), gives the movie's file the
/// subtitles in its folder, and the other files of the extensions the
/// settings name, when their path reads as a movie (D146). A consumer's
/// image belongs to the movie rather than its file, as the images the
/// consumers write do (D150).
///
/// # Errors
/// The database's.
pub async fn import_existing_movie_extras(
    pool: &PgPool,
    movie_id: i32,
    movie_path: &Path,
) -> Result<ExistingMovieExtras, sqlx::Error> {
    let mut result = ExistingMovieExtras::default();
    let stored = movies::movie_extra_files(pool, movie_id).await?;
    let folder = movie_path.to_path_buf();
    let listed = tokio::task::spawn_blocking(move || list_other_files(&folder))
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)));
    let on_disk: BTreeSet<String> = match listed {
        Ok(files) => files.into_iter().collect(),
        Err(error) => {
            tracing::warn!(path = %movie_path.display(), %error, "movie folder unreadable; extra files not scanned");
            return Ok(result);
        }
    };
    // The extras of the movie's extra versions' files aren't the main
    // file's (D186): renamed or recycled with it, they'd go with the
    // wrong file (D192). A version's file has none of its own, so they
    // stay unrecorded, and any recorded before are forgotten.
    let versions = movies::movie_versions(pool, Some(&[movie_id])).await?;
    let version_stems: Vec<String> = if versions.is_empty() {
        Vec::new()
    } else {
        movies::movie_version_files(pool, &[movie_id])
            .await?
            .iter()
            .map(|found| stem_of(Path::new(&found.file.relative_path)))
            .collect()
    };
    let version_names: Vec<&str> = versions
        .iter()
        .map(|version| version.name.as_str())
        .collect();
    let of_version = |relative: &str| is_version_extra(relative, &version_stems, &version_names);
    let gone: Vec<i32> = stored
        .iter()
        .filter(|extra| !on_disk.contains(&extra.relative_path) || of_version(&extra.relative_path))
        .map(|extra| extra.id)
        .collect();
    if !gone.is_empty() {
        movies::delete_movie_extra_files(pool, &gone).await?;
        result.forgotten = gone.len();
    }
    let Some(file) = movies::movie_files(pool, Some(&[movie_id]), None)
        .await?
        .into_iter()
        .next()
    else {
        return Ok(result);
    };
    let media = crate::media_settings::media_management(pool).await?;
    let wanted = wanted_extensions(&media.extra_file_extensions);
    let known: BTreeSet<&str> = stored
        .iter()
        .map(|extra| extra.relative_path.as_str())
        .collect();
    let movie_file_stem = stem_of(Path::new(&file.relative_path));
    let unknown: Vec<String> = on_disk
        .iter()
        .filter(|relative| !known.contains(relative.as_str()))
        .cloned()
        .collect();
    let folder = movie_path.to_path_buf();
    let found: HashMap<String, (&'static str, &'static str)> =
        tokio::task::spawn_blocking(move || {
            unknown
                .into_iter()
                .filter_map(|relative| {
                    let path = folder.join(&relative);
                    if is_subtitle(&extension_of(&path)) {
                        return None;
                    }
                    find_movie_metadata_file(
                        &path,
                        || crate::import::existing_extras::is_kodi_nfo(&path),
                        || crate::import::existing_extras::xml_root(&path),
                    )
                    .map(|found| (relative, found))
                })
                .collect()
        })
        .await
        .unwrap_or_default();
    for relative in on_disk
        .iter()
        .filter(|relative| !known.contains(relative.as_str()))
    {
        let path = movie_path.join(relative);
        let extension = extension_of(&path);
        if extension.is_empty() || of_version(relative) {
            continue;
        }
        let subtitle = is_subtitle(&extension);
        let metadata = found.get(relative).copied();
        if !subtitle && metadata.is_none() && !wanted.contains(&extension) {
            continue;
        }
        // Radarr's `ParseMinimalPathMovieInfo`: the path must read as a
        // movie.
        if parse_movie_path(&path.to_string_lossy()).is_none() {
            continue;
        }
        let mut row = NewMovieExtraFile {
            movie_id,
            movie_file_id: Some(file.id),
            relative_path: relative.clone(),
            extension,
            ..NewMovieExtraFile::default()
        };
        if let Some((consumer, metadata_type)) = metadata {
            row.kind = "metadata".to_owned();
            row.consumer = Some(consumer.to_owned());
            row.metadata_type = Some(metadata_type.to_owned());
            if metadata_type == MOVIE_IMAGE {
                row.movie_file_id = None;
            }
        } else if subtitle {
            let (language_id, tags, title, copy) = subtitle_info(relative, &movie_file_stem);
            row.kind = "subtitle".to_owned();
            row.language_id = Some(language_id);
            row.language_tags = tags;
            row.title = title;
            row.copy = copy;
        } else {
            row.kind = "other".to_owned();
        }
        movies::upsert_movie_extra_file(pool, &row).await?;
        result.added += 1;
    }
    tracing::info!(
        movie_id,
        added = result.added,
        forgotten = result.forgotten,
        "existing movie extra files scanned"
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, relative.as_bytes()).unwrap();
        path
    }

    fn source(root: &Path, video: PathBuf) -> MovieExtrasSource {
        MovieExtrasSource {
            movie_id: 1,
            movie_path: root.join("Movie (2021)"),
            movie_file_id: 7,
            movie_relative_path: "Movie (2021) Bluray-1080p.mkv".to_owned(),
            source_video: video,
            recursive: true,
            read_only: false,
            copy_using_hardlinks: true,
        }
    }

    #[test]
    fn subtitles_are_named_after_the_movie_file() {
        let root = tempfile::tempdir().unwrap();
        let video = write(root.path(), "dl/Movie.2021.1080p.BluRay-GRP.mkv");
        write(root.path(), "dl/Movie.2021.1080p.BluRay-GRP.en.srt");
        write(root.path(), "dl/Movie.2021.1080p.BluRay-GRP.en.forced.srt");
        write(root.path(), "dl/Subs/French.srt");
        write(root.path(), "dl/Movie.2021.1080p.BluRay-GRP.nfo");
        write(root.path(), "dl/Movie.2021.1080p.BluRay-GRP.txt");
        let wanted = wanted_extensions("srt,nfo");
        let mut names: Vec<(String, String)> = plan(&source(root.path(), video), &wanted)
            .into_iter()
            .map(|planned| (planned.row.kind, planned.row.relative_path))
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                (
                    "other".to_owned(),
                    "Movie (2021) Bluray-1080p.nfo".to_owned()
                ),
                (
                    "subtitle".to_owned(),
                    "Movie (2021) Bluray-1080p.en.forced.srt".to_owned()
                ),
                (
                    "subtitle".to_owned(),
                    "Movie (2021) Bluray-1080p.en.srt".to_owned()
                ),
            ],
            "French.srt matches neither the name nor the movie; a .txt isn't wanted"
        );
    }

    #[test]
    fn an_only_movie_takes_every_subtitle() {
        let root = tempfile::tempdir().unwrap();
        let video = write(root.path(), "dl/video.mkv");
        write(root.path(), "dl/Subs/2_English.srt");
        write(root.path(), "dl/Subs/3_English.srt");
        let names: Vec<String> = plan(&source(root.path(), video), &wanted_extensions("srt"))
            .into_iter()
            .map(|planned| planned.row.relative_path)
            .collect();
        assert_eq!(
            names,
            [
                "Movie (2021) Bluray-1080p.1.en.srt",
                "Movie (2021) Bluray-1080p.2.en.srt"
            ]
        );
    }

    #[test]
    fn other_extras_of_one_extension_get_copies() {
        let root = tempfile::tempdir().unwrap();
        let video = write(root.path(), "dl/Movie.2021.mkv");
        write(root.path(), "dl/Movie.2021.a.jpg");
        write(root.path(), "dl/Movie.2021.b.jpg");
        let names: Vec<String> = plan(&source(root.path(), video), &wanted_extensions("jpg"))
            .into_iter()
            .map(|planned| planned.row.relative_path)
            .collect();
        assert_eq!(
            names,
            [
                "Movie (2021) Bluray-1080p.jpg",
                "Movie (2021) Bluray-1080p.1.jpg"
            ]
        );
    }

    #[test]
    fn extras_follow_a_rename() {
        let extra = |id, kind: &str, relative: &str, language_id, copy| MovieExtraFile {
            id,
            movie_id: 1,
            movie_file_id: Some(7),
            kind: kind.to_owned(),
            relative_path: relative.to_owned(),
            extension: extension_of(Path::new(relative)),
            language_id,
            language_tags: Vec::new(),
            title: None,
            copy,
            consumer: None,
            metadata_type: None,
            hash: None,
        };
        let extras = [
            extra(
                1,
                "subtitle",
                "Old.en.srt",
                Some(MovieLanguage::ENGLISH.id),
                0,
            ),
            extra(
                2,
                "subtitle",
                "Old.fr.srt",
                Some(MovieLanguage::FRENCH.id),
                0,
            ),
            extra(3, "other", "Old.nfo", None, 0),
        ];
        let moved: Vec<String> = rename_plan(&extras, "New Name.mkv")
            .into_iter()
            .map(|(_, relative, _)| relative)
            .collect();
        assert_eq!(
            moved,
            ["New Name.en.srt", "New Name.fr.srt", "New Name.nfo"]
        );
    }

    #[test]
    fn a_subtitle_title_from_the_movie_name_isnt_kept() {
        let (language, tags, _, _) = subtitle_info(
            "Movie.2021.1080p.BluRay-GRP.en.forced.srt",
            "Movie.2021.1080p.BluRay-GRP",
        );
        assert_eq!(language, MovieLanguage::ENGLISH.id);
        assert_eq!(tags, ["forced"]);
    }

    #[test]
    fn a_versions_extras_arent_the_main_files() {
        let stems = ["Possible Heist (2021) Bluray-2160p - 4K".to_owned()];
        let names = ["4K", "Remux"];
        for of_version in [
            "Possible Heist (2021) Bluray-2160p - 4K.en.srt",
            "Subs/possible heist (2021) bluray-2160p - 4k.forced.srt",
            "Possible Heist (2021) - Remux.en.srt",
            "Possible Heist (2021) - REMUX.nfo",
        ] {
            assert!(is_version_extra(of_version, &stems, &names), "{of_version}");
        }
        for main in [
            "Possible Heist (2021) Bluray-1080p.en.srt",
            "Possible.Heist.2021.1080p.BluRay.x264-GRP.srt",
            "Possible Heist (2021) - 4K Fans.en.srt",
            "movie.nfo",
        ] {
            assert!(!is_version_extra(main, &stems, &names), "{main}");
        }
        assert!(!is_version_extra("Possible Heist - 4K.en.srt", &[], &[]));
    }
}
