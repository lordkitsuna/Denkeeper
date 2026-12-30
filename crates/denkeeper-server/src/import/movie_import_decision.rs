//! Judging one file for a movie import (Radarr's `ImportDecisionMaker`,
//! its `AggregationService` and the `MovieImport/Specifications`; D142).
//! A file is approved, skipped (it doesn't hold the download back; D8) or
//! rejected (it needs the user). Pure: the caller loads what is read.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use chrono::{DateTime, Utc};
use denkeeper_db::movies::{MovieFileRow, MovieHistoryEvent, MovieHistoryRow};
use denkeeper_organizer::NamingFormat;
use denkeeper_organizer::movie_file_name_builder::{
    MovieNamingConfig, NamingMovie, NamingMovieFile, build_movie_file_name,
};
use denkeeper_parser::movie_language::{MovieIsoLanguage, MovieLanguage};
use denkeeper_parser::movie_quality::{Modifier, MovieQuality, MovieQualitySource};
use denkeeper_parser::movie_quality_parser::{
    MovieQualityModel, find_by_source_and_resolution, parse_movie_quality, parse_movie_quality_name,
};
use denkeeper_parser::movie_title_parser::{movie_scene_title, parse_movie_path};
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;
use denkeeper_parser::quality::{DetectionSource, Revision};
use denkeeper_parser::upstream_regex::{Options, UpstreamRegex};
use denkeeper_profiles::custom_format::FormatInput;
use denkeeper_profiles::upgradable::ProperDownloadTypes;

use crate::import::import_decision::{Outcome, UpgradeCheck, unpacking};
use crate::import::media_files::{FoundFile, is_sample};
use crate::media_info::{MediaInfoModel, MediaInfos, augment};
use crate::movie_search::movie_decision::{MovieJudge, file_formats};
use crate::search::series_judge::formats_of;

/// Radarr's `NotMultiPartSpecification` patterns: `cd1`, `part2`,
/// `disc b` and the like, not at the start.
static MULTI_PART: LazyLock<[UpstreamRegex; 2]> = LazyLock::new(|| {
    [
        UpstreamRegex::fixed(
            r"(?<!^)(?<identifier>[ _.-]*(?:cd|dvd|p(?:(?:ar)?t)?|dis[ck])[ _.-]*[0-9]+)",
            Options::IGNORE_CASE,
        ),
        UpstreamRegex::fixed(
            r"(?<!^)(?<identifier>[ _.-]*(?:cd|dvd|p(?:(?:ar)?t)?|dis[ck])[ _.-]*[a-d]+)",
            Options::IGNORE_CASE,
        ),
    ]
});

/// What a download brings to each of its files.
pub struct MovieImportContext<'a> {
    pub judge: &'a MovieJudge,
    /// The movie's folder.
    pub movie_path: &'a Path,
    /// The download's title, parsed (`DownloadClientMovieInfo`).
    pub download: Option<&'a ParsedMovieInfo>,
    /// The download folder's name, parsed (`FolderMovieInfo`); `None` for
    /// a download that is one file.
    pub folder: Option<&'a ParsedMovieInfo>,
    /// The download's grabbed history rows, newest first.
    pub grabs: &'a [MovieHistoryRow],
    /// The movie's history, newest first.
    pub history: &'a [MovieHistoryRow],
    pub download_id: Option<&'a str>,
    /// The download's videos that aren't samples number more than one.
    pub other_video_files: bool,
    /// Every video file of the download, for the multi-part check.
    pub siblings: &'a [PathBuf],
    /// Bytes free where the movie lives; `None` when unknown.
    pub free_space: Option<i64>,
    /// Bytes that must stay free; `None` skips the check (D54).
    pub minimum_free_space: Option<i64>,
    /// Folder name prefixes a client is still writing in (D53).
    pub working_folders: &'a [String],
    pub propers: ProperDownloadTypes,
    pub naming: &'a MovieNamingConfig,
    pub naming_movie: &'a NamingMovie,
    /// Quality titles by Radarr quality id (the definitions').
    pub quality_titles: &'a HashMap<i32, String>,
    /// The files' media info, where ffprobe read it (D241).
    pub media_info: &'a MediaInfos,
}

/// What is known of a file after judging it (Radarr's `LocalMovie`).
#[derive(Debug, Clone)]
pub struct MovieFileDecision {
    pub file: FoundFile,
    /// Its path parsed (`FileMovieInfo`).
    pub file_info: Option<ParsedMovieInfo>,
    pub quality: MovieQualityModel,
    /// Radarr language ids, aggregated.
    pub languages: Vec<i32>,
    pub release_group: Option<String>,
    pub edition: Option<String>,
    pub scene_name: Option<String>,
    /// The grab's `IndexerFlags`.
    pub indexer_flags: i32,
    /// The grab's indexer, kept on the file for the Indexer condition
    /// (D191).
    pub indexer: Option<String>,
    /// The formats (id, name) of the name it will have, and their score.
    pub custom_formats: Vec<(i32, String)>,
    pub format_score: i32,
    pub outcome: Outcome,
    /// What ffprobe read of the file, kept on its row (D241).
    pub media_info: Option<MediaInfoModel>,
}

impl MovieFileDecision {
    /// The media info as its row keeps it (D241).
    #[must_use]
    pub fn stored_media_info(&self) -> Option<serde_json::Value> {
        self.media_info
            .as_ref()
            .and_then(|media| serde_json::to_value(media).ok())
    }
}

/// Radarr's `Confidence` for quality parts, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Confidence {
    Fallback,
    Default,
    Tag,
    MediaInfo,
}

/// One augmenter's reading (Radarr's `AugmentQualityResult`).
struct Augmented {
    source: MovieQualitySource,
    source_confidence: Confidence,
    resolution: i32,
    resolution_confidence: Confidence,
    modifier: Modifier,
    modifier_confidence: Confidence,
    /// `None` for media info, which names no revision.
    revision: Option<Revision>,
    revision_confidence: Confidence,
}

fn confidence(source: DetectionSource) -> Confidence {
    if source == DetectionSource::Name {
        Confidence::Tag
    } else {
        Confidence::Fallback
    }
}

fn augmented(model: &MovieQualityModel) -> Augmented {
    Augmented {
        source: model.quality.source,
        source_confidence: confidence(model.source_detection_source),
        resolution: model.quality.resolution,
        resolution_confidence: confidence(model.resolution_detection_source),
        modifier: model.quality.modifier,
        modifier_confidence: confidence(model.modifier_detection_source),
        revision: Some(model.revision),
        revision_confidence: confidence(model.revision_detection_source),
    }
}

/// Radarr's `AugmentQualityFromMediaInfo`: the resolution the video's
/// size names, and the source and modifier its title names (D241).
fn from_media_info(media: &MediaInfoModel) -> Option<Augmented> {
    let resolution = augment::resolution(media)?;
    let mut reading = Augmented {
        source: MovieQualitySource::Unknown,
        source_confidence: Confidence::Default,
        resolution,
        resolution_confidence: Confidence::MediaInfo,
        modifier: Modifier::None,
        modifier_confidence: Confidence::Default,
        revision: None,
        revision_confidence: Confidence::Default,
    };
    if let Some(title) = augment::title(media) {
        let parsed = parse_movie_quality_name(title);
        if parsed.quality.source != MovieQualitySource::Unknown
            && parsed.source_detection_source == DetectionSource::Name
        {
            reading.source = parsed.quality.source;
            reading.source_confidence = Confidence::MediaInfo;
            reading.modifier = parsed.quality.modifier;
            reading.modifier_confidence = Confidence::MediaInfo;
        }
    }
    Some(reading)
}

/// Radarr's `AggregateQuality`: the file's name, the folder's, the
/// download's, the file's media info (D241), then the grabbed release's
/// title, each part taken where it is surer. The video's own resolution
/// is surest.
#[must_use]
pub fn aggregate_quality(
    file: Option<&ParsedMovieInfo>,
    folder: Option<&ParsedMovieInfo>,
    download: Option<&ParsedMovieInfo>,
    media: Option<&MediaInfoModel>,
    grab_title: Option<&str>,
) -> MovieQualityModel {
    let grabbed = grab_title.map(parse_movie_quality);
    let readings = [
        file.map(|info| augmented(&info.quality)),
        folder.map(|info| augmented(&info.quality)),
        download.map(|info| augmented(&info.quality)),
        media.and_then(from_media_info),
        grabbed.as_ref().map(augmented),
    ];
    let mut source = MovieQualitySource::Unknown;
    let mut source_confidence = Confidence::Default;
    let mut resolution = 0;
    let mut resolution_confidence = Confidence::Default;
    let mut modifier = Modifier::None;
    let mut modifier_confidence = Confidence::Default;
    let mut revision = Revision::default();
    let mut revision_confidence = Confidence::Default;
    for reading in readings.into_iter().flatten() {
        if source == MovieQualitySource::Unknown
            || (reading.source_confidence > source_confidence
                && reading.source != MovieQualitySource::Unknown)
        {
            source = reading.source;
            source_confidence = reading.source_confidence;
        }
        if resolution == 0
            || (reading.resolution_confidence > resolution_confidence && reading.resolution > 0)
        {
            resolution = reading.resolution;
            resolution_confidence = reading.resolution_confidence;
        }
        if reading.modifier > modifier
            || (reading.modifier_confidence > modifier_confidence
                && reading.modifier != Modifier::None)
        {
            modifier = reading.modifier;
            modifier_confidence = reading.modifier_confidence;
        }
        if let Some(read) = reading.revision
            && (reading.revision_confidence > revision_confidence
                || (reading.revision_confidence == revision_confidence && read > revision))
        {
            revision = read;
            revision_confidence = reading.revision_confidence;
        }
    }
    MovieQualityModel {
        quality: find_by_source_and_resolution(source, resolution, modifier),
        revision,
        resolution_detection_source: match resolution_confidence {
            Confidence::MediaInfo => DetectionSource::MediaInfo,
            Confidence::Fallback => DetectionSource::Extension,
            _ => DetectionSource::Name,
        },
        source_detection_source: if source_confidence == Confidence::Fallback {
            DetectionSource::Extension
        } else {
            DetectionSource::Name
        },
        revision_detection_source: if revision_confidence == Confidence::Tag {
            DetectionSource::Name
        } else {
            DetectionSource::Unknown
        },
        ..MovieQualityModel::default()
    }
}

/// Radarr's `AggregateLanguage`: the movie's original language, replaced
/// by the file's, the folder's, the download's reading, then the audio
/// streams' languages (`AugmentLanguageFromMediaInfo`, D241), each that
/// names a language.
#[must_use]
pub fn aggregate_languages(
    original: i32,
    readings: &[Option<&ParsedMovieInfo>],
    media: Option<&MediaInfoModel>,
) -> Vec<i32> {
    let mut languages = vec![original];
    for info in readings.iter().flatten() {
        let found: Vec<i32> = info.languages.iter().map(|language| language.id).collect();
        if !found.is_empty() && found != [MovieLanguage::UNKNOWN.id] {
            languages = found;
        }
    }
    let audio: Vec<i32> = media
        .map(augment::audio_languages)
        .unwrap_or_default()
        .into_iter()
        .filter_map(MovieIsoLanguage::find)
        .map(|iso| iso.language.id)
        .collect();
    if !audio.is_empty() && audio != [MovieLanguage::UNKNOWN.id] {
        languages = audio;
    }
    languages
}

/// The first of the download's, the folder's and the file's readings that
/// has one (Radarr's `AggregateReleaseGroup` and `AggregateEdition`).
fn first_named(
    readings: [Option<&ParsedMovieInfo>; 3],
    field: impl Fn(&ParsedMovieInfo) -> Option<String>,
) -> Option<String> {
    readings
        .into_iter()
        .flatten()
        .find_map(|info| field(info).filter(|value| !value.trim().is_empty()))
}

/// Radarr's `SceneNameCalculator.GetSceneName`: the download's title for
/// its only video, else the file's name or the folder's when they are
/// scene names.
fn scene_name(context: &MovieImportContext<'_>, path: &Path) -> Option<String> {
    if !context.other_video_files
        && let Some(download) = context.download
    {
        return Some(remove_video_extension(&download.release_title));
    }
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    if movie_scene_title(&stem).is_some() {
        return Some(stem);
    }
    context
        .folder
        .map(|folder| folder.release_title.clone())
        .filter(|title| {
            !context.other_video_files
                && !title.trim().is_empty()
                && movie_scene_title(title).is_some()
        })
}

/// Radarr's `FileExtensions.RemoveFileExtension`: a known video or archive
/// extension goes.
fn remove_video_extension(title: &str) -> String {
    match title.rsplit_once('.') {
        Some((stem, extension))
            if crate::import::media_files::is_video(Path::new(&format!("x.{extension}")))
                || ["nzb", "torrent", "rar"].contains(&extension.to_lowercase().as_str()) =>
        {
            stem.to_owned()
        }
        _ => title.to_owned(),
    }
}

/// Radarr's `DetectSample` without the runtime (D28): `.flv`, `.strm`,
/// `.iso`, `.img` and `.m2ts` never are; otherwise the name says.
#[must_use]
pub fn is_movie_sample(file: &FoundFile) -> bool {
    let extension = file
        .path
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ["flv", "strm", "iso", "img", "m2ts"].contains(&extension.as_str()) {
        return false;
    }
    let name = if file.relative_path.is_empty() {
        file.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        file.relative_path.clone()
    };
    is_sample(&name, false)
}

/// Radarr's `NotMultiPartSpecification`: another file of the folder reads
/// the same once its part marker is gone.
fn multi_part(path: &Path, siblings: &[PathBuf]) -> bool {
    let text = path.to_string_lossy();
    let Some(parent) = path.parent() else {
        return false;
    };
    MULTI_PART.iter().any(|pattern| {
        if !pattern.is_match(&text) {
            return false;
        }
        let stripped = pattern.replace_all(&text, "");
        siblings
            .iter()
            .filter(|sibling| sibling.parent() == Some(parent))
            .filter(|sibling| pattern.replace_all(&sibling.to_string_lossy(), "") == stripped)
            .count()
            > 1
    })
}

/// Radarr's `AlreadyImportedSpecification`: the movie has a file and this
/// download was imported for it after its last grab. The date when so.
fn already_imported(context: &MovieImportContext<'_>) -> Option<DateTime<Utc>> {
    let download_id = context.download_id?;
    context.judge.file.as_ref()?;
    let of_download = |event: MovieHistoryEvent| {
        context
            .history
            .iter()
            .find(|row| row.download_id.as_deref() == Some(download_id) && row.event_type == event)
    };
    let imported = of_download(MovieHistoryEvent::DownloadFolderImported)?;
    match of_download(MovieHistoryEvent::Grabbed) {
        Some(grabbed) if grabbed.date > imported.date => None,
        Some(grabbed) if imported.date > grabbed.date => Some(imported.date),
        Some(_) => None,
        None => Some(imported.date),
    }
}

fn quality_name(id: i32) -> &'static str {
    MovieQuality::find_by_id(id).map_or("Unknown", |quality| quality.name)
}

/// Radarr's `UpgradeSpecification` against the movie's file.
fn not_an_upgrade(
    context: &MovieImportContext<'_>,
    quality: &MovieQualityModel,
    formats: (&[(i32, String)], i32),
    original_formats: (&[(i32, String)], i32),
) -> Option<String> {
    let judge = context.judge;
    let current = judge.file.as_ref()?;
    let compare =
        judge
            .profile
            .compare_qualities(quality.quality.id, current.quality.quality.id, false);
    if compare == Ordering::Less {
        return Some(format!(
            "Not an upgrade for existing movie file. Existing quality: {}. New Quality {}.",
            quality_name(current.quality.quality.id),
            quality.quality.name
        ));
    }
    if compare == Ordering::Equal
        && context.propers != ProperDownloadTypes::DoNotPrefer
        && quality.revision < current.quality.revision
    {
        return Some("Not a quality revision upgrade for existing movie file(s)".to_owned());
    }
    let names = |found: &[(i32, String)]| {
        found
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (new_formats, new_score) = formats;
    let current_names = current.format_names.join(", ");
    let current_score = current.format_score;
    if compare == Ordering::Equal && new_score < current_score {
        let (before, before_score) = original_formats;
        if before_score > current_score {
            return Some(format!(
                "Not a Custom Format upgrade for existing movie file(s). AfterRename: [{}] ({new_score}) do not improve on Existing: [{current_names}] ({current_score}) even though BeforeRename: [{}] ({before_score}) did.",
                names(new_formats),
                names(before)
            ));
        }
        return Some(format!(
            "Not a Custom Format upgrade for existing movie file(s). New: [{}] ({new_score}) do not improve on Existing: [{current_names}] ({current_score})",
            names(new_formats)
        ));
    }
    None
}

/// Whether a rejection needs the user (D8); the others are skips.
fn blocks(message: &str) -> bool {
    const SKIPS: [&str; 5] = [
        "Sample",
        "Not an upgrade for existing movie file",
        "Not a quality revision upgrade",
        "Not a Custom Format upgrade",
        "Movie file already imported at",
    ];
    !SKIPS.iter().any(|skip| message.starts_with(skip))
}

/// What the user chose for a file in manual import; `None` keeps what
/// was read.
#[derive(Debug, Clone, Default)]
pub struct ChosenMovieFile {
    pub quality: Option<MovieQualityModel>,
    /// Radarr language ids.
    pub languages: Option<Vec<i32>>,
    pub release_group: Option<String>,
    pub indexer_flags: Option<i32>,
}

/// Judges one file. `file.path` is where it is now.
#[must_use]
pub fn decide_movie_file(context: &MovieImportContext<'_>, file: FoundFile) -> MovieFileDecision {
    decide(context, file, None, UpgradeCheck::Required)
}

/// [`decide_movie_file`] with `upgrades` saying whether the file must be
/// an upgrade of the movie's (a download imported anyway: it needn't).
#[must_use]
pub fn decide_movie_file_with(
    context: &MovieImportContext<'_>,
    file: FoundFile,
    upgrades: UpgradeCheck,
) -> MovieFileDecision {
    decide(context, file, None, upgrades)
}

/// Manual import's judging (Radarr's `ReprocessItem`): the file read,
/// the user's choices put over what was read, then the formats and the
/// specifications. A name nothing parses isn't rejected: the movie was
/// chosen (D151).
#[must_use]
pub fn decide_chosen_movie_file(
    context: &MovieImportContext<'_>,
    file: FoundFile,
    chosen: &ChosenMovieFile,
) -> MovieFileDecision {
    decide(context, file, Some(chosen), UpgradeCheck::Required)
}

fn decide(
    context: &MovieImportContext<'_>,
    file: FoundFile,
    chosen: Option<&ChosenMovieFile>,
    upgrades: UpgradeCheck,
) -> MovieFileDecision {
    let judge = context.judge;
    let path_text = file.path.to_string_lossy().into_owned();
    let file_info = parse_movie_path(&path_text);
    let existing_file = file.path.starts_with(context.movie_path);
    let grab_title = context.grabs.first().map(|grab| grab.source_title.as_str());
    let indexer_flags = context
        .grabs
        .first()
        .and_then(|grab| grab.data["indexerFlags"].as_str())
        .map_or(0, crate::movie_search::movie_specs::flag_bits);
    let indexer = context
        .grabs
        .first()
        .and_then(|grab| grab.data["indexer"].as_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let readings = [file_info.as_ref(), context.folder, context.download];
    let media = context.media_info.get(&file.path);
    let mut decision = MovieFileDecision {
        quality: aggregate_quality(
            file_info.as_ref(),
            context.folder,
            context.download,
            media,
            grab_title,
        ),
        languages: aggregate_languages(judge.movie.original_language, &readings, media),
        media_info: media.cloned(),
        release_group: first_named(
            [context.download, context.folder, file_info.as_ref()],
            |info| info.release_group.clone(),
        ),
        edition: first_named(
            [context.download, context.folder, file_info.as_ref()],
            |info| Some(info.edition.clone()),
        ),
        scene_name: scene_name(context, &file.path),
        indexer_flags,
        indexer,
        custom_formats: Vec::new(),
        format_score: 0,
        outcome: Outcome::Approved,
        file_info,
        file,
    };
    if let Some(chosen) = chosen {
        if let Some(quality) = &chosen.quality {
            decision.quality = *quality;
        }
        if let Some(languages) = &chosen.languages {
            decision.languages.clone_from(languages);
        }
        if chosen.release_group.is_some() {
            decision.release_group.clone_from(&chosen.release_group);
        }
        if let Some(flags) = chosen.indexer_flags {
            decision.indexer_flags = flags;
        }
    }
    // Radarr's `Augment`: nothing parsed from any name.
    if chosen.is_none()
        && decision.file_info.is_none()
        && context.folder.is_none()
        && context.download.is_none()
    {
        decision.outcome = Outcome::Rejected(vec!["Unable to parse file".to_owned()]);
        return decision;
    }
    let (after, original) = local_formats(context, &decision);
    decision.custom_formats.clone_from(&after.0);
    decision.format_score = after.1;

    let mut reasons: Vec<String> = Vec::new();
    // Radarr's specifications, each one's rejection kept.
    if let Some(date) = already_imported(context) {
        reasons.push(format!(
            "Movie file already imported at {}",
            date.format("%Y-%m-%d %H:%M:%S")
        ));
    }
    if !existing_file
        && let (Some(free), Some(minimum)) = (context.free_space, context.minimum_free_space)
        && free < decision.file.size + minimum
    {
        reasons.push("Not enough free space".to_owned());
    }
    if !existing_file && !context.grabs.is_empty() {
        let movie_id = judge.movie.id;
        if context.grabs.iter().all(|grab| grab.movie_id != movie_id) {
            reasons.push(format!(
                "Movie [{} ({})][{}, {}] was not found in the grabbed release: {}",
                judge.movie.title,
                judge.movie.year,
                judge.movie.imdb_id.as_deref().unwrap_or_default(),
                judge.movie.tmdb_id,
                context.grabs[0].source_title
            ));
        }
    }
    if multi_part(&decision.file.path, context.siblings) {
        reasons
            .push("File is suspected multi-part file, Denkeeper doesn't support this".to_owned());
    }
    if !existing_file && is_movie_sample(&decision.file) {
        reasons.push("Sample".to_owned());
    }
    if !existing_file && unpacking(&decision.file.path, context.working_folders) {
        reasons.push("File is still being unpacked".to_owned());
    }
    // Imported anyway: the file replaces the movie's whatever its quality
    // and score.
    if upgrades == UpgradeCheck::Required
        && let Some(reason) = not_an_upgrade(
            context,
            &decision.quality,
            (&after.0, after.1),
            (&original.0, original.1),
        )
    {
        reasons.push(reason);
    }
    decision.outcome = if reasons.is_empty() {
        Outcome::Approved
    } else if reasons.iter().any(|reason| blocks(reason)) {
        Outcome::Rejected(reasons)
    } else {
        Outcome::Skipped(reasons)
    };
    decision
}

type Scored = (Vec<(i32, String)>, i32);

/// Radarr's `UpdateMovieCustomFormats`: the formats of the name the file
/// will get (built by the naming settings), and of its name now.
fn local_formats(
    context: &MovieImportContext<'_>,
    decision: &MovieFileDecision,
) -> (Scored, Scored) {
    let judge = context.judge;
    let current_name = decision
        .file
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    // The name it will get reads the formats of the file as stored.
    let as_stored = MovieFileRow {
        id: 0,
        movie_id: judge.movie.id,
        relative_path: current_name.clone(),
        size: decision.file.size,
        date_added: Utc::now(),
        scene_name: decision.scene_name.clone(),
        release_group: decision.release_group.clone(),
        edition: decision.edition.clone(),
        original_file_path: None,
        indexer_flags: decision.indexer_flags,
        indexer: decision.indexer.clone(),
        quality_id: decision.quality.quality.id,
        revision_version: i16::try_from(decision.quality.revision.version).unwrap_or(1),
        revision_real: i16::try_from(decision.quality.revision.real).unwrap_or(0),
        revision_is_repack: decision.quality.revision.is_repack,
        languages: decision.languages.clone(),
        media_info: None,
    };
    let (stored_formats, _) =
        file_formats(&judge.profile, &judge.formats, &judge.movie, &as_stored);
    let naming_formats: Vec<NamingFormat> = stored_formats
        .iter()
        .filter_map(|(id, _)| judge.formats.iter().find(|format| format.id == *id))
        .map(|format| NamingFormat {
            name: format.name.clone(),
            include_when_renaming: format.include_when_renaming,
        })
        .collect();
    let naming_file = NamingMovieFile {
        scene_name: decision.scene_name.clone(),
        relative_path: None,
        path: Some(decision.file.path.to_string_lossy().into_owned()),
        release_group: decision.release_group.clone(),
        edition: decision.edition.clone(),
        quality_title: context
            .quality_titles
            .get(&decision.quality.quality.id)
            .cloned()
            .unwrap_or_else(|| decision.quality.quality.name.to_owned()),
        revision_version: decision.quality.revision.version,
        revision_real: decision.quality.revision.real,
    };
    let built = build_movie_file_name(
        context.naming,
        context.naming_movie,
        &naming_file,
        &naming_formats,
    )
    .unwrap_or_default();
    let simple = decision
        .scene_name
        .clone()
        .unwrap_or_else(|| current_name.clone());
    let parsed = ParsedMovieInfo {
        movie_titles: vec![judge.movie.title.clone()],
        original_title: String::new(),
        release_title: decision.scene_name.clone().unwrap_or_default(),
        simple_release_title: denkeeper_parser::movie_title_parser::simplify_release_title(&simple),
        quality: decision.quality,
        release_group: decision.release_group.clone(),
        release_hash: String::new(),
        edition: decision.edition.clone().unwrap_or_default(),
        year: judge.movie.year,
        imdb_id: String::new(),
        tmdb_id: 0,
        hardcoded_subs: None,
        languages: Vec::new(),
    };
    let score = |file_name: &str| {
        let mut input = FormatInput::from_movie(
            &parsed,
            decision.file.size,
            &decision.languages,
            Some(judge.movie.year),
            Some(judge.movie.original_language),
        );
        input.filename = Some(file_name);
        input.indexer_flags = decision.indexer_flags;
        input.indexer = decision.indexer.as_deref();
        formats_of(&judge.profile, &judge.formats, &input)
    };
    (score(&built), score(&current_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(title: &str) -> ParsedMovieInfo {
        denkeeper_parser::movie_title_parser::parse_movie_title(title, false).expect("parses")
    }

    #[test]
    fn the_surest_reading_of_each_part_wins() {
        // The file says nothing of the source; the download names it.
        let file = parsed("Some.Movie.2021.1080p.mkv");
        let download = parsed("Some.Movie.2021.1080p.BluRay.x264-GRP");
        let quality = aggregate_quality(Some(&file), None, Some(&download), None, None);
        assert_eq!(quality.quality.name, "Bluray-1080p");
        // A proper in the grabbed title beats the file's default revision.
        let quality = aggregate_quality(
            Some(&download),
            None,
            None,
            None,
            Some("Some.Movie.2021.1080p.BluRay.PROPER.x264-GRP"),
        );
        assert_eq!(quality.revision.version, 2);
    }

    fn video(width: i32, height: i32) -> MediaInfoModel {
        MediaInfoModel {
            width,
            height,
            ..MediaInfoModel::default()
        }
    }

    #[test]
    fn the_videos_size_settles_the_resolution() {
        // A name that gives a source and no resolution (D241's case).
        let file = parsed("A.Fictional.Film.2001.BluRay.AV1-GRP.mkv");
        let by_name = aggregate_quality(Some(&file), None, None, None, None);
        assert_eq!(
            by_name.resolution_detection_source,
            DetectionSource::Extension,
            "the name names no resolution, only the extension guesses: {by_name:?}"
        );
        let read = video(1920, 1040);
        let quality = aggregate_quality(Some(&file), None, None, Some(&read), None);
        assert_eq!(quality.quality.name, "Bluray-1080p", "{quality:?}");
        assert_eq!(
            quality.resolution_detection_source,
            DetectionSource::MediaInfo,
            "{quality:?}"
        );
        // Upstream's MediaInfo confidence is above a name's.
        let named = parsed("Some.Movie.2021.1080p.BluRay.x264-GRP");
        let quality = aggregate_quality(Some(&named), None, None, Some(&video(1280, 720)), None);
        assert_eq!(quality.quality.name, "Bluray-720p", "the video wins");
        assert_eq!(quality.revision.version, 1, "media info names no revision");
        // A container title naming a source gives it.
        let titled = MediaInfoModel {
            title: Some("Some Movie 2021 Remux".to_owned()),
            ..video(3840, 2160)
        };
        let bare = parsed("Some.Movie.2021.mkv");
        let quality = aggregate_quality(Some(&bare), None, None, Some(&titled), None);
        assert_eq!(quality.quality.resolution, 2160, "{quality:?}");
    }

    #[test]
    fn audio_languages_come_last_and_win() {
        use crate::media_info::model::AudioStream;
        let english = MovieLanguage::ENGLISH.id;
        let french = parsed("Some.Movie.2021.FRENCH.1080p.BluRay.x264-GRP");
        let audio = |language: &str| AudioStream {
            language: language.to_owned(),
            ..AudioStream::default()
        };
        let media = MediaInfoModel {
            audio_streams: vec![audio("jpn"), audio("und")],
            ..MediaInfoModel::default()
        };
        assert_eq!(
            aggregate_languages(english, &[Some(&french)], Some(&media)),
            [MovieLanguage::JAPANESE.id],
            "`und` names no language"
        );
        let undetermined = MediaInfoModel {
            audio_streams: vec![audio("und")],
            ..MediaInfoModel::default()
        };
        assert_eq!(
            aggregate_languages(english, &[Some(&french)], Some(&undetermined)),
            [MovieLanguage::FRENCH.id],
            "no readable audio language keeps the name's"
        );
    }

    #[test]
    fn languages_fall_back_to_the_original() {
        let english = MovieLanguage::ENGLISH.id;
        let unknown = parsed("Some.Movie.2021.1080p.BluRay.x264-GRP");
        assert_eq!(
            aggregate_languages(english, &[Some(&unknown)], None),
            [english]
        );
        let french = parsed("Some.Movie.2021.FRENCH.1080p.BluRay.x264-GRP");
        assert_eq!(
            aggregate_languages(english, &[Some(&french), Some(&unknown)], None),
            [MovieLanguage::FRENCH.id]
        );
    }

    #[test]
    fn multi_part_files_need_a_sibling() {
        let one = PathBuf::from("/downloads/Movie/Movie.2021.cd1.mkv");
        let two = PathBuf::from("/downloads/Movie/Movie.2021.cd2.mkv");
        assert!(
            multi_part(&one, &[one.clone(), two.clone()]),
            "a cd1 file with its cd2 is a multi-part movie"
        );
        assert!(
            !multi_part(&one, std::slice::from_ref(&one)),
            "a cd1 file alone is no multi-part movie"
        );
        let plain = PathBuf::from("/downloads/Movie/Movie.2021.mkv");
        assert!(
            !multi_part(&plain, &[plain.clone(), two]),
            "a file without a part marker is no multi-part movie"
        );
    }

    #[test]
    fn samples_by_name_and_extension() {
        let found = |path: &str| FoundFile {
            path: PathBuf::from(path),
            relative_path: path.trim_start_matches('/').to_owned(),
            size: 1,
            modified: None,
        };
        assert!(
            is_movie_sample(&found("/d/Movie.2021.sample.mkv")),
            "a file named sample is a sample"
        );
        assert!(
            !is_movie_sample(&found("/d/Movie.2021.sample.m2ts")),
            "a Blu-ray stream is never taken for a sample"
        );
        assert!(
            !is_movie_sample(&found("/d/Movie.2021.mkv")),
            "a file not named sample is no sample"
        );
    }

    #[test]
    fn rejections_that_need_the_user() {
        assert!(
            !blocks("Sample"),
            "a sample is skipped, not shown to the user"
        );
        assert!(
            !blocks(
                "Not an upgrade for existing movie file. Existing quality: Bluray-1080p. New Quality WEBDL-1080p."
            ),
            "a file that is no upgrade is skipped, not shown to the user"
        );
        assert!(
            blocks("File is still being unpacked"),
            "a file still unpacking needs the user"
        );
        assert!(
            blocks("Not enough free space"),
            "a lack of free space needs the user"
        );
    }
}
