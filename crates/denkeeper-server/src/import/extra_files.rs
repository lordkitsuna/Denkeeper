//! Extra files beside an imported episode (upstream's `ExtraService`,
//! `SubtitleService` and `OtherExtraService`; D69): subtitles and other
//! files the media management settings name, imported with the episode,
//! named after it, moved with it on a rename and recycled with it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use denkeeper_db::library::{self, ExtraFile, NewExtraFile};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_parser::language::{IsoLanguage, Language};
use denkeeper_parser::language_parser::{parse_language_tags, parse_subtitle_language};
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::title_parser::parse_path;

use crate::import::media_files::{is_sample, is_video};
use crate::import::recycle_bin;
use crate::import::reflink;
use crate::import::reflink::CloneSource;
use crate::import::transfer::{self, Mode};

/// Upstream's `SubtitleFileExtensions`.
pub(crate) const SUBTITLE_EXTENSIONS: [&str; 15] = [
    ".aqt", ".ass", ".idx", ".jss", ".psb", ".rt", ".smi", ".srt", ".ssa", ".sub", ".txt", ".utf",
    ".utf8", ".utf-8", ".vtt",
];

/// What an imported episode file brings to its extras.
#[derive(Debug, Clone)]
pub struct ExtrasSource<'a> {
    pub series_id: i32,
    pub series_path: &'a str,
    pub episode_file_id: i32,
    /// The episode file's new path, relative to the series folder.
    pub episode_relative_path: &'a str,
    pub season_number: Option<i32>,
    /// Where the video came from.
    pub source_video: &'a Path,
    /// Look in subfolders too: the video came from a folder of its own
    /// (upstream: the import had folder information).
    pub recursive: bool,
    /// The source stays (a torrent seeding, a copy): extras are copied
    /// (hardlinked when hardlinks are on) instead of moved.
    pub read_only: bool,
    pub copy_using_hardlinks: bool,
    /// The video's name, parsed.
    pub file_info: Option<&'a ParsedEpisodeInfo>,
}

/// One extra to bring in: its source and the row it will have.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Planned {
    source: PathBuf,
    row: NewExtraFile,
}

/// Upstream's `ExtraFileExtensions`: `srt, .nfo` → `.srt`, `.nfo`.
pub(crate) fn wanted_extensions(setting: &str) -> Vec<String> {
    setting
        .split(',')
        .map(|extension| extension.trim_matches([' ', '.']))
        .filter(|extension| !extension.is_empty())
        .map(|extension| format!(".{extension}"))
        .collect()
}

pub(crate) fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default()
}

pub(crate) fn stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn list_files(folder: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(current) = folders.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if recursive {
                    folders.push(entry.path());
                }
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    files
}

/// Upstream's match: the name starts with the video's, or its season and
/// episode numbers are the video's.
fn matches_video(file: &Path, video_stem: &str, info: Option<&ParsedEpisodeInfo>) -> bool {
    if stem_of(file)
        .to_lowercase()
        .starts_with(&video_stem.to_lowercase())
    {
        return true;
    }
    let Some(info) = info else {
        return false;
    };
    parse_path(&file.to_string_lossy()).is_some_and(|parsed| {
        !parsed.episode_numbers.is_empty()
            && parsed.season_numbers == info.season_numbers
            && parsed.episode_numbers == info.episode_numbers
    })
}

/// Upstream's subtitle suffix, Sonarr's and Radarr's alike:
/// `.{title}[ - copy]` or `.{copy}`, the language's two-letter code (none
/// for an unknown language), the tags.
pub(crate) fn subtitle_suffix(
    language_code: Option<&str>,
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
    if let Some(language_code) = language_code {
        suffix.push('.');
        suffix.push_str(language_code);
    }
    if !tags.is_empty() {
        suffix.push('.');
        suffix.push_str(&tags.join("."));
    }
    suffix
}

/// A language's two-letter code in a subtitle's name; none for the
/// unknown language or one without a code.
fn iso_code(language: Language) -> Option<&'static str> {
    if language == Language::UNKNOWN {
        return None;
    }
    IsoLanguage::get(language).map(|iso| iso.two_letter_code)
}

/// The episode file's folder and stem, relative to the series folder.
pub(crate) fn target_relative(
    episode_relative_path: &str,
    suffix: &str,
    extension: &str,
) -> String {
    let episode = Path::new(episode_relative_path);
    let name = format!("{}{suffix}{extension}", stem_of(episode));
    match episode
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        Some(parent) => parent.join(name).to_string_lossy().into_owned(),
        None => name,
    }
}

/// Blocking: what to import, by upstream's rules.
fn plan(source: &ExtrasSource<'_>, wanted: &[String]) -> Vec<Planned> {
    let Some(folder) = source.source_video.parent() else {
        return Vec::new();
    };
    let video_stem = stem_of(source.source_video);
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
        if SUBTITLE_EXTENSIONS.contains(&extension.to_lowercase().as_str()) {
            subtitles.push(file);
        } else {
            others.push(file);
        }
    }
    let base = |kind: &str, extension: String, relative_path: String| NewExtraFile {
        series_id: source.series_id,
        episode_file_id: Some(source.episode_file_id),
        season_number: source.season_number,
        kind: kind.to_owned(),
        relative_path,
        extension,
        ..NewExtraFile::default()
    };
    let mut planned = Vec::new();

    let mut matched: Vec<PathBuf> = subtitles
        .iter()
        .filter(|file| matches_video(file, &video_stem, source.file_info))
        .cloned()
        .collect();
    // Upstream: any subtitle when the episode is the folder's only video.
    if matched.is_empty() && !subtitles.is_empty() {
        let videos: Vec<PathBuf> = list_files(folder, true)
            .into_iter()
            .filter(|file| is_video(file))
            .collect();
        if videos.len() <= 2 {
            let real: Vec<&PathBuf> = videos
                .iter()
                .filter(|file| !is_sample(&file.to_string_lossy(), false))
                .collect();
            if real.len() == 1 {
                tracing::warn!(video = %source.source_video.display(), "importing every subtitle file of the folder for its only episode");
                matched.clone_from(&subtitles);
            }
        }
    }
    let mut groups: BTreeMap<(i32, Vec<String>, String), Vec<PathBuf>> = BTreeMap::new();
    for file in matched {
        let name = file.to_string_lossy().into_owned();
        let language = parse_subtitle_language(&name);
        let tags = parse_language_tags(&name);
        groups
            .entry((language.id, tags, extension_of(&file)))
            .or_default()
            .push(file);
    }
    for ((language_id, tags, extension), files) in groups {
        let language = Language::by_id(language_id).unwrap_or(Language::UNKNOWN);
        let multiple = files.len() > 1;
        for (index, file) in files.into_iter().enumerate() {
            let copy = if multiple {
                i32::try_from(index + 1).unwrap_or(i32::MAX)
            } else {
                0
            };
            let suffix = subtitle_suffix(iso_code(language), copy, &tags, multiple, None);
            let relative = target_relative(source.episode_relative_path, &suffix, &extension);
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
            matches_video(file, &video_stem, source.file_info)
        })
        .collect();
    let multiple = matched_others.len() > 1;
    for (index, file) in matched_others.into_iter().enumerate() {
        let copy = if multiple {
            i32::try_from(index + 1).unwrap_or(i32::MAX)
        } else {
            0
        };
        let suffix = if multiple {
            format!(".{copy}")
        } else {
            String::new()
        };
        let extension = extension_of(&file);
        let relative = target_relative(source.episode_relative_path, &suffix, &extension);
        let mut row = base("other", extension, relative);
        row.copy = copy;
        planned.push(Planned { source: file, row });
    }
    planned
}

/// Imports the extras of an episode file just imported (upstream's
/// `ExtraService.ImportEpisode`), when the media management settings ask
/// for them. A file that can't be brought in is logged and left; the
/// number imported.
///
/// # Errors
/// The database's.
pub async fn import_extras(pool: &PgPool, source: &ExtrasSource<'_>) -> Result<usize, sqlx::Error> {
    let media = crate::media_settings::media_management(pool).await?;
    if !media.import_extra_files {
        return Ok(0);
    }
    let wanted = wanted_extensions(&media.extra_file_extensions);
    if wanted.is_empty() {
        return Ok(0);
    }
    let owned = OwnedSource::from(source);
    let mode = if !source.read_only {
        Mode::Move
    } else if source.copy_using_hardlinks {
        Mode::HardlinkOrCopy
    } else {
        Mode::Copy
    };
    let reflinks = crate::media_settings::use_reflinks(pool).await?;
    let series_path = PathBuf::from(source.series_path);
    let (placed, reflinked) = tokio::task::spawn_blocking(move || {
        let source = owned.borrow();
        // The extras made by a reflink, to record (D216).
        let mut reflinked: Vec<(PathBuf, CloneSource)> = Vec::new();
        let placed = plan(&source, &wanted)
            .into_iter()
            .filter(|planned| {
                let destination = series_path.join(&planned.row.relative_path);
                let moved = transfer::place_with(&planned.source, &destination, mode, reflinks)
                    .and_then(|placed| {
                        transfer::finish(&placed.temporary, &destination, &planned.source, mode)
                            .map(|()| placed.reflink_of)
                    });
                match moved {
                    Ok(reflink_of) => {
                        reflinked.extend(reflink_of.map(|of| (destination, of)));
                        true
                    }
                    Err(error) => {
                        tracing::warn!(file = %planned.source.display(), %error, "extra file not imported");
                        false
                    }
                }
            })
            .collect::<Vec<_>>();
        (placed, reflinked)
    })
    .await
    .unwrap_or_default();
    for planned in &placed {
        library::upsert_extra_file(pool, &planned.row).await?;
        tracing::info!(file = %planned.row.relative_path, kind = %planned.row.kind, "extra file imported");
    }
    reflink::record_made(pool, &reflinked).await;
    Ok(placed.len())
}

/// [`ExtrasSource`] owned, to cross into a blocking task.
struct OwnedSource {
    series_id: i32,
    series_path: String,
    episode_file_id: i32,
    episode_relative_path: String,
    season_number: Option<i32>,
    source_video: PathBuf,
    recursive: bool,
    read_only: bool,
    copy_using_hardlinks: bool,
    file_info: Option<ParsedEpisodeInfo>,
}

impl From<&ExtrasSource<'_>> for OwnedSource {
    fn from(source: &ExtrasSource<'_>) -> Self {
        Self {
            series_id: source.series_id,
            series_path: source.series_path.to_owned(),
            episode_file_id: source.episode_file_id,
            episode_relative_path: source.episode_relative_path.to_owned(),
            season_number: source.season_number,
            source_video: source.source_video.to_path_buf(),
            recursive: source.recursive,
            read_only: source.read_only,
            copy_using_hardlinks: source.copy_using_hardlinks,
            file_info: source.file_info.cloned(),
        }
    }
}

impl OwnedSource {
    fn borrow(&self) -> ExtrasSource<'_> {
        ExtrasSource {
            series_id: self.series_id,
            series_path: &self.series_path,
            episode_file_id: self.episode_file_id,
            episode_relative_path: &self.episode_relative_path,
            season_number: self.season_number,
            source_video: &self.source_video,
            recursive: self.recursive,
            read_only: self.read_only,
            copy_using_hardlinks: self.copy_using_hardlinks,
            file_info: self.file_info.as_ref(),
        }
    }
}

/// Blocking: extras of files being replaced or deleted go to the recycle
/// bin with them (upstream's `EpisodeFileDeletedEvent` handler).
pub fn recycle_extras(bin: &str, series_path: &Path, extras: &[ExtraFile]) {
    recycle_stored_extras(bin, series_path, extras, "extra file not deleted");
}

/// A stored extra file's fields that renaming and recycling read, the
/// same for an episode file's extras and a movie file's.
pub(crate) trait StoredExtra: Clone {
    /// `subtitle`, `other` or `metadata`.
    fn kind(&self) -> &str;
    /// Relative to the series' or movie's folder.
    fn relative_path(&self) -> &str;
    fn extension(&self) -> &str;
    fn language_id(&self) -> Option<i32>;
    fn language_tags(&self) -> &[String];
    fn title(&self) -> Option<&str>;
    fn copy(&self) -> i32;
}

impl StoredExtra for ExtraFile {
    fn kind(&self) -> &str {
        &self.kind
    }

    fn relative_path(&self) -> &str {
        &self.relative_path
    }

    fn extension(&self) -> &str {
        &self.extension
    }

    fn language_id(&self) -> Option<i32> {
        self.language_id
    }

    fn language_tags(&self) -> &[String] {
        &self.language_tags
    }

    fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    fn copy(&self) -> i32 {
        self.copy
    }
}

/// Blocking: each extra still on disk under `folder` to the recycle bin,
/// in its subfolder there; one that can't go is warned of with
/// `not_deleted`. Nothing in a dry run.
pub(crate) fn recycle_stored_extras<E: StoredExtra>(
    bin: &str,
    folder: &Path,
    extras: &[E],
    not_deleted: &'static str,
) {
    if crate::dry_run::active() {
        return;
    }
    for extra in extras {
        let path = folder.join(extra.relative_path());
        if !path.is_file() {
            continue;
        }
        let subfolder = recycle_bin::subfolder(folder, extra.relative_path());
        if let Err(error) = recycle_bin::recycle_file(bin, &path, &subfolder) {
            tracing::warn!(path = %path.display(), %error, "{not_deleted}");
        }
    }
}

/// Upstream's `MoveFilesAfterRename`: the episode file's extras follow
/// its new name. Subtitles keep their language, tags, title and copy;
/// other extras their copy. The number moved.
///
/// # Errors
/// The database's.
pub async fn move_extras_after_rename(
    pool: &PgPool,
    series_path: &Path,
    episode_file_id: i32,
    episode_relative_path: &str,
) -> Result<usize, sqlx::Error> {
    let extras = library::episode_files_extras(pool, &[episode_file_id]).await?;
    let extras: Vec<ExtraFile> = extras
        .into_iter()
        .filter(|extra| extra.kind != "metadata")
        .collect();
    if extras.is_empty() {
        return Ok(0);
    }
    let moves = rename_plan(&extras, episode_relative_path);
    let done =
        move_renamed_extras(series_path, moves, "unable to move extra file after rename").await;
    for (extra, relative, copy) in &done {
        library::move_extra_file(pool, extra.id, relative, *copy).await?;
    }
    Ok(done.len())
}

/// The file-system part of `MoveFilesAfterRename`, Sonarr's and Radarr's
/// alike: each of `moves` (an extra, its new path under `root` and copy)
/// whose path changes is moved there, its folders made; one that fails,
/// or whose new name another file holds (never replaced, as upstream's
/// `MoveFile`), is warned of with `not_moved` and left out, keeping its
/// old name. The moves done.
pub(crate) async fn move_renamed_extras<E: StoredExtra + Send + 'static>(
    root: &Path,
    moves: Vec<(E, String, i32)>,
    not_moved: &'static str,
) -> Vec<(E, String, i32)> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || move_renamed(&root, moves, not_moved))
        .await
        .unwrap_or_default()
}

/// Blocking: [`move_renamed_extras`]'s moves.
fn move_renamed<E: StoredExtra>(
    root: &Path,
    moves: Vec<(E, String, i32)>,
    not_moved: &str,
) -> Vec<(E, String, i32)> {
    moves
        .into_iter()
        .filter(|(extra, relative, _)| {
            if relative == extra.relative_path() {
                return false;
            }
            let (from, to) = (root.join(extra.relative_path()), root.join(relative));
            let moved = to
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| transfer::rename_unless_taken(&from, &to));
            if let Err(error) = &moved {
                tracing::warn!(from = %from.display(), %error, "{not_moved}");
            }
            moved.is_ok()
        })
        .collect()
}

/// What sets subtitles apart (upstream's `AggregateString`): language,
/// title, tags, extension.
type SubtitleKey = (Option<i32>, Option<String>, Vec<String>, String);

/// Each extra's new path and copy after a rename.
fn rename_plan(extras: &[ExtraFile], episode_relative_path: &str) -> Vec<(ExtraFile, String, i32)> {
    renamed_extras(extras, episode_relative_path, |language_id| {
        iso_code(
            language_id
                .and_then(Language::by_id)
                .unwrap_or(Language::UNKNOWN),
        )
    })
}

/// Each extra's new path and copy after its file's rename to
/// `relative_path`, Sonarr's and Radarr's alike: subtitles keep their
/// language, title and tags, and a group of them alike numbers its
/// copies on from the highest; other extras keep their copy. Metadata is
/// left out. `code_of` gives a stored language id's two-letter code.
pub(crate) fn renamed_extras<E, F>(
    extras: &[E],
    relative_path: &str,
    code_of: F,
) -> Vec<(E, String, i32)>
where
    E: StoredExtra,
    F: Fn(Option<i32>) -> Option<&'static str>,
{
    let mut moves = Vec::new();
    let mut groups: BTreeMap<SubtitleKey, Vec<&E>> = BTreeMap::new();
    for extra in extras.iter().filter(|extra| extra.kind() == "subtitle") {
        groups
            .entry((
                extra.language_id(),
                extra.title().map(str::to_owned),
                extra.language_tags().to_vec(),
                extra.extension().to_owned(),
            ))
            .or_default()
            .push(extra);
    }
    for ((language_id, title, tags, extension), mut group) in groups {
        let multiple = group.len() > 1;
        group.sort_by_key(|extra| std::cmp::Reverse(extra.copy()));
        let mut next = group.first().map_or(0, |extra| extra.copy());
        let code = code_of(language_id);
        for extra in group {
            let mut copy = extra.copy();
            if multiple && copy == 0 {
                next += 1;
                copy = next;
            }
            let suffix = subtitle_suffix(code, copy, &tags, multiple, title.as_deref());
            moves.push((
                extra.clone(),
                target_relative(relative_path, &suffix, &extension),
                copy,
            ));
        }
    }
    for extra in extras.iter().filter(|extra| extra.kind() == "other") {
        let suffix = if extra.copy() > 0 {
            format!(".{}", extra.copy())
        } else {
            String::new()
        };
        moves.push((
            extra.clone(),
            target_relative(relative_path, &suffix, extra.extension()),
            extra.copy(),
        ));
    }
    moves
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

    fn source<'a>(video: &'a Path, info: Option<&'a ParsedEpisodeInfo>) -> ExtrasSource<'a> {
        ExtrasSource {
            series_id: 1,
            series_path: "/tv/Show",
            episode_file_id: 7,
            episode_relative_path: "Season 1/Show - S01E02 - Title.mkv",
            season_number: Some(1),
            source_video: video,
            recursive: true,
            read_only: false,
            copy_using_hardlinks: true,
            file_info: info,
        }
    }

    #[test]
    fn extensions_from_the_setting() {
        assert_eq!(
            wanted_extensions("srt, .nfo,,  ass "),
            [".srt", ".nfo", ".ass"]
        );
        assert!(
            wanted_extensions(" ").is_empty(),
            "a blank setting wants no extensions"
        );
    }

    #[test]
    fn subtitles_and_extras_named_after_the_episode() {
        let root = tempfile::tempdir().unwrap();
        let video = write(root.path(), "Show.S01E02.720p/Show.S01E02.720p.mkv");
        write(root.path(), "Show.S01E02.720p/Show.S01E02.720p.en.srt");
        write(
            root.path(),
            "Show.S01E02.720p/Subs/Show.S01E02.720p.en.forced.srt",
        );
        write(root.path(), "Show.S01E02.720p/Subs/2_English.srt");
        write(root.path(), "Show.S01E02.720p/Show.S01E02.720p.de.srt");
        write(root.path(), "Show.S01E02.720p/Show.S01E02.720p.nfo");
        write(root.path(), "Show.S01E02.720p/other.nfo");
        write(root.path(), "Show.S01E02.720p/Show.S01E03.720p.srt");
        let info = parse_path(&video.to_string_lossy());
        let planned = plan(
            &source(&video, info.as_ref()),
            &wanted_extensions("srt,nfo"),
        );
        let mut names: Vec<(&str, &str)> = planned
            .iter()
            .map(|planned| {
                (
                    planned.row.kind.as_str(),
                    planned.row.relative_path.as_str(),
                )
            })
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                ("other", "Season 1/Show - S01E02 - Title.nfo"),
                ("subtitle", "Season 1/Show - S01E02 - Title.de.srt"),
                ("subtitle", "Season 1/Show - S01E02 - Title.en.forced.srt"),
                ("subtitle", "Season 1/Show - S01E02 - Title.en.srt"),
            ],
            "{planned:#?}"
        );
    }

    #[test]
    fn the_only_episode_takes_every_subtitle() {
        let root = tempfile::tempdir().unwrap();
        let video = write(root.path(), "Release/video.mkv");
        write(root.path(), "Release/Subs/a.English.srt");
        write(root.path(), "Release/Subs/b.English.srt");
        write(root.path(), "Release/sample.mkv");
        let planned = plan(&source(&video, None), &wanted_extensions("srt"));
        let mut names: Vec<&str> = planned
            .iter()
            .map(|planned| planned.row.relative_path.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "Season 1/Show - S01E02 - Title.1.en.srt",
                "Season 1/Show - S01E02 - Title.2.en.srt",
            ]
        );
    }

    #[test]
    fn renames_keep_language_tags_and_copies() {
        let extra =
            |id: i32, kind: &str, path: &str, language: Option<i32>, tags: &[&str], copy| {
                ExtraFile {
                    id,
                    series_id: 1,
                    episode_file_id: Some(7),
                    season_number: Some(1),
                    kind: kind.to_owned(),
                    relative_path: path.to_owned(),
                    extension: Path::new(path)
                        .extension()
                        .map(|extension| format!(".{}", extension.to_string_lossy()))
                        .unwrap_or_default(),
                    language_id: language,
                    language_tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
                    title: None,
                    copy,
                    consumer: None,
                    metadata_type: None,
                    hash: None,
                }
            };
        let extras = [
            extra(1, "subtitle", "Season 1/Old.en.srt", Some(1), &[], 0),
            extra(
                2,
                "subtitle",
                "Season 1/Old.en.forced.srt",
                Some(1),
                &["forced"],
                0,
            ),
            extra(3, "other", "Season 1/Old.nfo", None, &[], 0),
        ];
        let moves = rename_plan(&extras, "Season 1/New Name.mkv");
        let mut paths: Vec<&str> = moves.iter().map(|(_, path, _)| path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(
            paths,
            [
                "Season 1/New Name.en.forced.srt",
                "Season 1/New Name.en.srt",
                "Season 1/New Name.nfo",
            ]
        );
    }

    #[test]
    fn a_rename_keeps_an_extra_whose_new_name_is_taken() {
        let stored = |id: i32, kind: &str, path: &str| ExtraFile {
            id,
            series_id: 1,
            episode_file_id: Some(7),
            season_number: Some(1),
            kind: kind.to_owned(),
            relative_path: path.to_owned(),
            extension: extension_of(Path::new(path)),
            language_id: None,
            language_tags: Vec::new(),
            title: None,
            copy: 0,
            consumer: None,
            metadata_type: None,
            hash: None,
        };
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "Season 1/Old.en.srt");
        write(root.path(), "Season 1/Old.nfo");
        let untracked = root.path().join("Season 1/New Name.nfo");
        fs::write(&untracked, b"watched").unwrap();
        let moves = vec![
            (
                stored(1, "subtitle", "Season 1/Old.en.srt"),
                "Season 1/New Name.en.srt".to_owned(),
                0,
            ),
            (
                stored(2, "other", "Season 1/Old.nfo"),
                "Season 1/New Name.nfo".to_owned(),
                0,
            ),
        ];
        let done = move_renamed(root.path(), moves, "not moved");
        let ids: Vec<i32> = done.iter().map(|(extra, _, _)| extra.id).collect();
        assert_eq!(ids, [1], "only the free name is taken: {done:?}");
        assert!(
            root.path().join("Season 1/New Name.en.srt").is_file(),
            "the subtitle takes its free new name"
        );
        assert_eq!(
            fs::read(&untracked).unwrap(),
            b"watched",
            "the file at the new name is kept"
        );
        assert!(
            root.path().join("Season 1/Old.nfo").is_file(),
            "the extra keeps its old name"
        );
    }
}
