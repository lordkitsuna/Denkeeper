//! Judging one file for import (upstream's `ImportDecisionMaker` with the
//! `EpisodeImport/Specifications`; D8, D28). A file is approved, skipped
//! (it doesn't hold the download back) or rejected (it needs the user).

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;

use chrono::{DateTime, Utc};

use denkeeper_db::library::SeriesType;
use denkeeper_db::library::{EpisodeView, StoredFile};
use denkeeper_matching::episode_match::{Decision, MatchedEpisode, match_episodes};
use denkeeper_matching::file_match::match_file;
use denkeeper_matching::library::SeriesLibrary;
use denkeeper_parser::language::IsoLanguage;
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::quality::{DetectionSource, Quality, QualityModel, QualitySource};
use denkeeper_parser::quality_parser::parse_quality_name;
use denkeeper_parser::title_parser::parse_path;
use denkeeper_parser::title_parser::parse_season_folder;
use denkeeper_parser::title_parser::parse_title;
use denkeeper_profiles::custom_format::FormatInput;

use crate::import::media_files::{FoundFile, is_sample};
use crate::media_info::{MediaInfoModel, MediaInfos, augment};
use crate::search::languages::{file_languages, original_language};
use crate::search::series_judge::{SeriesJudge, episode_titles, formats_of};
use denkeeper_parser::language::Language;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Approved,
    /// Not imported, and fine that way (D8): sample, not an upgrade.
    Skipped(Vec<String>),
    /// Needs the user: the download stays `importBlocked`.
    Rejected(Vec<String>),
}

/// Whether a file must be an upgrade of the library's file to be
/// imported: always, but for a download waiting for removal that the
/// user imports anyway, for shows and movies alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeCheck {
    Required,
    /// The not-an-upgrade checks (quality, revision, custom format score)
    /// are passed over; every other check still applies, and the file
    /// replaces the library's as an upgrade would.
    Overridden,
}

/// The messages a not-an-upgrade skip gives, shows' and movies' alike
/// (upstream's `UpgradeSpecification` reasons): a skip whose reasons are
/// all these is lifted by [`UpgradeCheck::Overridden`].
const NOT_AN_UPGRADE: [&str; 3] = [
    "Not an upgrade for existing ",
    "Not a quality revision upgrade",
    "Not a Custom Format upgrade",
];

/// Whether `reasons`, a skipped file's, are all "not an upgrade" ones
/// (not a sample, an extra or a file already imported): what makes a
/// download that imported nothing wait for removal.
#[must_use]
pub fn not_an_upgrade(reasons: &[String]) -> bool {
    !reasons.is_empty()
        && reasons.iter().all(|reason| {
            NOT_AN_UPGRADE
                .iter()
                .any(|prefix| reason.starts_with(prefix))
        })
}

/// What is known of the file after judging it.
#[derive(Debug, Clone)]
pub struct FileDecision {
    pub file: FoundFile,
    pub parsed: Option<ParsedEpisodeInfo>,
    pub episodes: Vec<MatchedEpisode>,
    pub quality: QualityModel,
    pub format_score: i32,
    /// The custom formats it matches, by id and name (for naming; D43).
    pub custom_formats: Vec<(i32, String)>,
    pub outcome: Outcome,
    /// Upstream's `LocalEpisode.Languages` (aggregated).
    pub languages: Vec<Language>,
    /// The grab's `IndexerFlags`.
    pub indexer_flags: i32,
    /// What ffprobe read of the file, kept on its row (D241).
    pub media_info: Option<MediaInfoModel>,
}

impl FileDecision {
    #[must_use]
    pub fn episode_ids(&self) -> Vec<i32> {
        let mut ids: Vec<i32> = self.episodes.iter().map(|held| held.episode_id).collect();
        ids.dedup();
        ids
    }

    /// The media info as its row keeps it (D241).
    #[must_use]
    pub fn stored_media_info(&self) -> Option<serde_json::Value> {
        self.media_info
            .as_ref()
            .and_then(|media| serde_json::to_value(media).ok())
    }
}

/// Sonarr's `AugmentQualityFromMediaInfo` over the quality the names gave
/// (D241): the video's resolution is surest, and a source its title
/// names beats the names'.
pub(crate) fn with_media_info(quality: QualityModel, media: &MediaInfoModel) -> QualityModel {
    let Some(resolution) = augment::resolution(media) else {
        return quality;
    };
    let mut source = quality.quality.source;
    let mut source_detection_source = quality.source_detection_source;
    if let Some(title) = augment::title(media) {
        let parsed = parse_quality_name(title);
        if parsed.quality.source != QualitySource::Unknown
            && parsed.source_detection_source == DetectionSource::Name
        {
            source = parsed.quality.source;
            source_detection_source = DetectionSource::Name;
        }
    }
    QualityModel {
        quality: Quality::find_by_source_and_resolution(source, resolution),
        source_detection_source,
        resolution_detection_source: DetectionSource::MediaInfo,
        ..quality
    }
}

/// Sonarr's `AugmentLanguageFromMediaInfo`, last of the readings: the
/// audio streams' languages, when any is one upstream knows.
pub(crate) fn with_audio_languages(
    languages: Vec<Language>,
    media: Option<&MediaInfoModel>,
) -> Vec<Language> {
    let audio: Vec<Language> = media
        .map(augment::audio_languages)
        .unwrap_or_default()
        .into_iter()
        .filter_map(IsoLanguage::find)
        .map(|iso| iso.language)
        .collect();
    if audio.is_empty() || audio == [Language::UNKNOWN] {
        languages
    } else {
        audio
    }
}

/// What a download brings to each of its files.
pub struct ImportContext<'a> {
    pub judge: &'a SeriesJudge,
    /// The series' files and the episodes each holds.
    pub files: &'a [StoredFile],
    /// The episodes the grab promised; empty when not grabbed here.
    pub grabbed_episode_ids: &'a [i32],
    /// The download's title, parsed: the fallback for a single file whose
    /// own name says too little, and the multi-season check.
    pub download: Option<&'a ParsedEpisodeInfo>,
    /// The name of the folder the files are in, parsed (upstream's
    /// `FolderEpisodeInfo`); `None` for a download that is a single file.
    pub folder: Option<&'a ParsedEpisodeInfo>,
    /// The download holds one video file.
    pub single_file: bool,
    /// Bytes free where the series lives; `None` when unknown.
    pub free_space: Option<i64>,
    /// Bytes that must stay free after the import; `None` skips the check
    /// (the media management settings; D54).
    pub minimum_free_space: Option<i64>,
    /// The grab's `IndexerFlags` (0 when not grabbed here).
    pub indexer_flags: i32,
    /// The download's indexer, when known (D191).
    pub indexer: Option<&'a str>,
    /// Folder name prefixes a client is still writing in (the download
    /// client settings' working folders; D53).
    pub working_folders: &'a [String],
    /// The files' media info, where ffprobe read it (D241).
    pub media_info: &'a MediaInfos,
}

/// Upstream's `NotUnpackingSpecification`, Radarr's and Lidarr's alike: a
/// folder holding the file starts with a working folder's name.
pub(crate) fn unpacking(path: &std::path::Path, working_folders: &[String]) -> bool {
    path.ancestors().skip(1).any(|folder| {
        folder.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            working_folders
                .iter()
                .any(|working| !working.is_empty() && name.starts_with(working.as_str()))
        })
    })
}

/// A rejection before the specifications; the quality is what the name
/// (or the download) says, for manual import to show.
fn reject(file: FoundFile, parsed: Option<ParsedEpisodeInfo>, reason: &str) -> FileDecision {
    FileDecision {
        file,
        quality: parsed.as_ref().map_or_else(
            || QualityModel::new(Quality::UNKNOWN),
            |parsed| parsed.quality,
        ),
        parsed,
        episodes: Vec::new(),
        format_score: 0,
        custom_formats: Vec::new(),
        outcome: Outcome::Rejected(vec![reason.to_owned()]),
        languages: Vec::new(),
        indexer_flags: 0,
        media_info: None,
    }
}

/// Why an ambiguous file needs a review: what each numbering reads it as,
/// the default's first (`1x07 by the aired order, 1x08 by Chronological
/// Order`).
fn ambiguity_reason(
    judge: &SeriesJudge,
    library: &SeriesLibrary,
    matched: &denkeeper_matching::episode_match::EpisodeMatch,
) -> String {
    let numbers = |episodes: &[MatchedEpisode]| {
        let mut ids: Vec<i32> = episodes.iter().map(|held| held.episode_id).collect();
        ids.dedup();
        ids.iter()
            .filter_map(|id| judge.episodes.get(id))
            .map(|episode| format!("{}x{:02}", episode.season_number, episode.episode_number))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let named = |ordering_id: Option<i32>| {
        library
            .orderings
            .iter()
            .find(|ordering| Some(ordering.id) == ordering_id)
            .map_or_else(
                || "another numbering".to_owned(),
                |ordering| {
                    if ordering.is_aired_order() {
                        "the aired order".to_owned()
                    } else {
                        ordering.name.clone()
                    }
                },
            )
    };
    if matched.decided_by == Decision::TitleDisagrees {
        let named = matched
            .alternatives
            .first()
            .map_or_else(String::new, |reading| numbers(&reading.episodes));
        return format!(
            "The file's number reads {}, but its title names {named}; check the episodes, then import.",
            numbers(&matched.episodes)
        );
    }
    let readings: Vec<String> = std::iter::once((matched.ordering_id, &matched.episodes))
        .chain(
            matched
                .alternatives
                .iter()
                .map(|reading| (Some(reading.ordering_id), &reading.episodes)),
        )
        .map(|(ordering_id, episodes)| format!("{} by {}", numbers(episodes), named(ordering_id)))
        .collect();
    format!(
        "Episode numbering differs between orderings ({}); check the episodes, then import. Episode Numbering on the series' Edit page decides it for good.",
        readings.join(", ")
    )
}

/// Judges one file. `file.path` is where it is now.
#[must_use]
pub fn decide_file(context: &ImportContext<'_>, file: FoundFile) -> FileDecision {
    decide_file_with(context, file, UpgradeCheck::Required)
}

/// [`decide_file`] with `upgrades` saying whether the file must be an
/// upgrade of the library's (a download imported anyway: it needn't).
#[must_use]
pub fn decide_file_with(
    context: &ImportContext<'_>,
    file: FoundFile,
    upgrades: UpgradeCheck,
) -> FileDecision {
    let judge = context.judge;
    if unpacking(&file.path, context.working_folders) {
        return reject(file, None, "File is still being unpacked");
    }
    let path = file.path.to_string_lossy().into_owned();
    let own = parse_path(&path);
    let fallback = context.single_file.then_some(context.download).flatten();
    let Some(library) = judge.library.as_ref() else {
        return reject(file, own, "Series has no episodes yet");
    };
    let file_name = file
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut chosen = own.clone();
    let mut matched = own
        .as_ref()
        .map(|parsed| match_file(library, parsed, &file_name));
    // A name read as the whole season whose title names one episode of it
    // is that episode (D254).
    if let (Some(parsed), Some(found)) = (chosen.as_mut(), matched.as_ref())
        && parsed.full_season
        && found.episodes.len() == 1
    {
        parsed.full_season = false;
    }
    if matched
        .as_ref()
        .is_none_or(|found| found.episodes.is_empty())
        && let Some(download) = fallback
    {
        matched = Some(match_episodes(library, download));
        chosen = Some(download.clone());
    }
    let Some(parsed) = chosen else {
        return reject(file, None, "Unable to parse file");
    };
    let Some(matched) = matched.filter(|found| !found.episodes.is_empty()) else {
        return reject(file, Some(parsed), "Invalid season or episode");
    };
    if matched.is_ambiguous() {
        // The default's reading stays on the rejection, so Manual Import
        // shows it to be checked rather than an empty row (D246).
        let reason = ambiguity_reason(judge, library, &matched);
        return FileDecision {
            episodes: matched.episodes,
            ..reject(file, Some(parsed), &reason)
        };
    }
    // Upstream's quality augmentation, simplified: the file's own, else the
    // download's, then the video's own resolution (D241).
    let mut quality = parsed.quality;
    if quality.quality == Quality::UNKNOWN
        && let Some(download) = context.download
    {
        quality = download.quality;
    }
    let media = context.media_info.get(&file.path);
    if let Some(media) = media {
        quality = with_media_info(quality, media);
    }
    let file_name = file
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let titles = episode_titles(&judge.episodes, &matched.episode_ids());
    let own_languages = own
        .as_ref()
        .map(|own| own.languages.clone())
        .unwrap_or_default();
    let download_languages = context
        .download
        .map(|download| download.languages.clone())
        .unwrap_or_default();
    let original = original_language(judge.info.original_language.as_deref());
    let languages = with_audio_languages(
        file_languages(original, &[&own_languages, &download_languages], &titles),
        media,
    );
    let mut input = FormatInput::from_parsed(&parsed, file.size);
    input.languages = &languages;
    input.original_language = Some(original);
    input.indexer_flags = context.indexer_flags;
    input.indexer = context.indexer;
    input.source = Some(quality.quality.source);
    input.resolution = quality.quality.resolution;
    input.filename = file_name.as_deref();
    let (custom_formats, format_score) = formats_of(&judge.profile, &judge.formats, &input);
    let episodes = matched.episodes;
    let episode_ids: Vec<i32> = episodes.iter().map(|held| held.episode_id).collect();
    let special = episode_ids.iter().any(|id| {
        judge
            .episodes
            .get(id)
            .is_some_and(|episode| episode.season_number == 0)
    });
    let outcome = judge_file(
        context,
        &file,
        &Candidate {
            parsed: &parsed,
            file_info: own.as_ref(),
            episode_ids: &episode_ids,
            quality: &quality,
            format_score,
            special,
            chosen: false,
            upgrades,
        },
    );
    let media_info = context.media_info.get(&file.path).cloned();
    FileDecision {
        file,
        parsed: Some(parsed),
        episodes,
        quality,
        format_score,
        custom_formats,
        outcome,
        languages,
        indexer_flags: context.indexer_flags,
        media_info,
    }
}

/// Judges a file for the episodes the user chose, at the quality and in
/// the languages chosen (upstream's `ManualImportService.ReprocessItem`).
/// The season no longer has to come from the name, so a multi-season
/// pack's file isn't rejected for lacking one.
#[must_use]
pub fn decide_chosen(
    context: &ImportContext<'_>,
    file: FoundFile,
    episode_ids: &[i32],
    quality: QualityModel,
    languages: Vec<Language>,
    release_group: Option<String>,
) -> FileDecision {
    let judge = context.judge;
    let path = file.path.to_string_lossy().into_owned();
    let mut parsed = parse_path(&path).unwrap_or_else(|| ParsedEpisodeInfo::new(&path));
    parsed.quality = quality;
    if release_group.is_some() {
        parsed.release_group = release_group;
    }
    let file_name = file
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let original = original_language(judge.info.original_language.as_deref());
    let mut input = FormatInput::from_parsed(&parsed, file.size);
    input.languages = &languages;
    input.original_language = Some(original);
    input.indexer_flags = context.indexer_flags;
    input.indexer = context.indexer;
    input.source = Some(quality.quality.source);
    input.resolution = quality.quality.resolution;
    input.filename = file_name.as_deref();
    let (custom_formats, format_score) = formats_of(&judge.profile, &judge.formats, &input);
    let special = episode_ids.iter().any(|id| {
        judge
            .episodes
            .get(id)
            .is_some_and(|episode| episode.season_number == 0)
    });
    let outcome = judge_file(
        context,
        &file,
        &Candidate {
            parsed: &parsed,
            file_info: Some(&parsed),
            episode_ids,
            quality: &quality,
            format_score,
            special,
            chosen: true,
            upgrades: UpgradeCheck::Required,
        },
    );
    let media_info = context.media_info.get(&file.path).cloned();
    FileDecision {
        file,
        parsed: Some(parsed),
        episodes: episode_ids
            .iter()
            .map(|id| MatchedEpisode {
                episode_id: *id,
                part: 0,
            })
            .collect(),
        quality,
        format_score,
        custom_formats,
        outcome,
        languages,
        indexer_flags: context.indexer_flags,
        media_info,
    }
}

/// Upstream's `ImportRejectionReason` for one of the messages above, and
/// whether the rejection is temporary (`RejectionType`).
#[must_use]
pub fn rejection_reason(message: &str) -> (&'static str, bool) {
    const REASONS: [(&str, &str, bool); 22] = [
        (
            "Episode does not have a title and recently aired",
            "titleMissing",
            true,
        ),
        (
            "Episode has a TBA title and recently aired",
            "titleTba",
            true,
        ),
        (
            "Episode does not have an absolute episode number and recently aired",
            "missingAbsoluteEpisodeNumber",
            true,
        ),
        ("File is still being unpacked", "unpacking", true),
        ("Unable to parse file", "unableToParse", false),
        ("Invalid season or episode", "invalidSeasonOrEpisode", false),
        (
            "Series has no episodes yet",
            "invalidSeasonOrEpisode",
            false,
        ),
        (
            "Single episode file contains all episodes",
            "fullSeason",
            false,
        ),
        (
            "Unable to determine season of file in multi-season pack",
            "multiSeason",
            false,
        ),
        ("File is in a season", "multiSeason", false),
        (
            "Episode file on disk contains more episodes",
            "existingFileHasMoreEpisodes",
            false,
        ),
        (
            "Not an upgrade for existing episode file",
            "notQualityUpgrade",
            false,
        ),
        (
            "Not a quality revision upgrade",
            "notRevisionUpgrade",
            false,
        ),
        (
            "Not a Custom Format upgrade",
            "notCustomFormatUpgrade",
            false,
        ),
        ("Not enough free space", "minimumFreeSpace", true),
        (
            "This show has individual episode mappings on TheXEM",
            "unverifiedSceneMapping",
            false,
        ),
        ("Sample", "sample", false),
        ("Unknown Series", "unknownSeries", false),
        ("Multiple series match", "multipleSeries", false),
        ("Episodes not selected", "noEpisodes", false),
        ("Episode already imported", "episodeAlreadyImported", false),
        ("A file already exists at", "error", false),
    ];
    if message.contains("was not found in the grabbed release")
        || message.contains("were not found in the grabbed release")
    {
        return ("episodeNotFoundInRelease", false);
    }
    if message.contains("was unexpected considering the")
        || message.contains("were unexpected considering the")
    {
        return ("episodeUnexpected", false);
    }
    REASONS
        .iter()
        .find(|(prefix, _, _)| message.starts_with(prefix))
        .map_or(("unknown", false), |(_, reason, temporary)| {
            (*reason, *temporary)
        })
}

/// What a file is taken to be, for [`judge_file`].
struct Candidate<'a> {
    parsed: &'a ParsedEpisodeInfo,
    /// The file's own path, parsed (upstream's `FileEpisodeInfo`): not the
    /// download's title `parsed` may have fallen back on.
    file_info: Option<&'a ParsedEpisodeInfo>,
    episode_ids: &'a [i32],
    quality: &'a QualityModel,
    format_score: i32,
    /// It holds a special (season 0).
    special: bool,
    /// The user picked the episodes: no multi-season check (upstream's
    /// `ReprocessItem` drops the `MultiSeason` rejections).
    chosen: bool,
    upgrades: UpgradeCheck,
}

/// The specifications in upstream's order; the first failure decides.
fn judge_file(context: &ImportContext<'_>, file: &FoundFile, candidate: &Candidate<'_>) -> Outcome {
    let Candidate {
        parsed,
        file_info,
        episode_ids,
        quality,
        format_score,
        special,
        chosen,
        upgrades,
    } = *candidate;
    let judge = context.judge;
    let rejected = |reason: String| Outcome::Rejected(vec![reason]);
    if parsed.full_season {
        return rejected(
            "Single episode file contains all episodes in seasons. Review file name or manually import"
                .to_owned(),
        );
    }
    let episodes: Vec<&EpisodeView> = episode_ids
        .iter()
        .filter_map(|id| judge.episodes.get(id))
        .collect();
    if !chosen
        && in_multi_season_pack(context.download, context.folder)
        && let Some(reason) =
            multi_season_rejection(file_info, judge.info.series_type, &file.path, &episodes)
    {
        return rejected(reason);
    }
    if let Some(library) = judge.library.as_ref()
        && let Some(reason) =
            unexpected_for_folder(library, &judge.episodes, file_info, context.folder)
    {
        return rejected(reason);
    }
    if !context.grabbed_episode_ids.is_empty() {
        let unexpected: Vec<String> = episode_ids
            .iter()
            .filter(|id| !context.grabbed_episode_ids.contains(id))
            .filter_map(|id| judge.episodes.get(id))
            .map(|episode| format!("{}x{:02}", episode.season_number, episode.episode_number))
            .collect();
        match unexpected.as_slice() {
            [] => {}
            [one] => {
                return rejected(format!(
                    "Episode {one} was not found in the grabbed release: {}",
                    parsed.release_title
                ));
            }
            many => {
                return rejected(format!(
                    "Episodes {} were not found in the grabbed release: {}",
                    many.join(", "),
                    parsed.release_title
                ));
            }
        }
    }
    if is_sample(&file.relative_path, special) {
        return Outcome::Skipped(vec!["Sample".to_owned()]);
    }
    let existing: Vec<&StoredFile> = context
        .files
        .iter()
        .filter(|stored| stored.episode_ids.iter().any(|id| episode_ids.contains(id)))
        .collect();
    if existing.iter().any(|stored| {
        stored
            .episode_ids
            .iter()
            .any(|id| !episode_ids.contains(id))
    }) {
        return rejected(
            "Episode file on disk contains more episodes than this file contains".to_owned(),
        );
    }
    if let Some(reason) = unverified_scene_numbering(&episodes) {
        return rejected(reason);
    }
    // Imported anyway: the file replaces the library's whatever its
    // quality and score.
    let compared: &[&StoredFile] = match upgrades {
        UpgradeCheck::Required => &existing,
        UpgradeCheck::Overridden => &[],
    };
    for stored in compared {
        let Some(current) = judge.file_quality(stored.id) else {
            continue;
        };
        let compare =
            judge
                .profile
                .compare_qualities(quality.quality.id, current.quality.id, false);
        if compare == Ordering::Less {
            return Outcome::Skipped(vec![format!(
                "Not an upgrade for existing episode file(s). Existing quality: {}. New Quality {}.",
                current.quality.name, quality.quality.name
            )]);
        }
        if compare == Ordering::Equal && quality.revision < current.revision {
            return Outcome::Skipped(vec![
                "Not a quality revision upgrade for existing episode file(s)".to_owned(),
            ]);
        }
        let current_score = judge.file_score(stored.id);
        if compare == Ordering::Equal && format_score < current_score {
            return Outcome::Skipped(vec![format!(
                "Not a Custom Format upgrade for existing episode file(s). New: ({format_score}) do not improve on Existing: ({current_score})"
            )]);
        }
    }
    let now = Utc::now();
    if judge.absolute_number_required
        && let Some(reason) = absolute_number_missing(judge.info.series_type, &episodes, now)
    {
        return Outcome::Rejected(vec![reason]);
    }
    if let Some(reason) = episode_title_missing(judge, episode_ids, now) {
        return Outcome::Rejected(vec![reason]);
    }
    if let Some(free) = context.free_space
        && let Some(minimum) = context.minimum_free_space
        && free < file.size + minimum
    {
        return rejected("Not enough free space".to_owned());
    }
    Outcome::Approved
}

/// Upstream's `MatchesFolderSpecification`: when the name of the folder
/// the file is in maps to episodes, every episode the file's own name
/// maps to must be one of them. Both are matched as a release is, so a
/// season's episode 0 is found by title (upstream's
/// `ParseSpecialEpisodeTitle`).
fn unexpected_for_folder(
    library: &SeriesLibrary,
    episodes: &HashMap<i32, EpisodeView>,
    file_info: Option<&ParsedEpisodeInfo>,
    folder_info: Option<&ParsedEpisodeInfo>,
) -> Option<String> {
    let folder_info = folder_info?;
    let file_info = file_info?;
    let folder_ids = match_episodes(library, folder_info).episode_ids();
    if folder_ids.is_empty() {
        return None;
    }
    let file_ids = match_episodes(library, file_info).episode_ids();
    let unexpected: Vec<String> = file_ids
        .iter()
        .filter(|id| !folder_ids.contains(id))
        .filter_map(|id| episodes.get(id))
        .map(|episode| format!("{}x{:02}", episode.season_number, episode.episode_number))
        .collect();
    match unexpected.as_slice() {
        [] => None,
        [one] => Some(format!(
            "Episode {one} was unexpected considering the {} folder name",
            folder_info.release_title
        )),
        many => Some(format!(
            "Episodes {} were unexpected considering the {} folder name",
            many.join(", "),
            folder_info.release_title
        )),
    }
}

/// Upstream's `MultiSeasonPackSpecification.MaxFolderDepth`: how many
/// folders above a file are read for its season.
const MAX_FOLDER_DEPTH: usize = 3;

/// The download's title or its folder's name spans several seasons
/// (upstream's `MultiSeasonPackSpecification`).
fn in_multi_season_pack(
    download: Option<&ParsedEpisodeInfo>,
    folder: Option<&ParsedEpisodeInfo>,
) -> bool {
    download.is_some_and(ParsedEpisodeInfo::is_multi_season)
        || folder.is_some_and(ParsedEpisodeInfo::is_multi_season)
}

/// Upstream's `MultiSeasonPackSpecification`, for a file of a multi-season
/// pack: its own name (`file_info`) must say its season (a date does, an
/// absolute number does for anime), and an absolute-only file in a season
/// folder must be matched to `episodes` of that season, in the display
/// numbering or the scene one. Packs often restart absolute numbering each
/// season, so the folder is the only hint of the season.
fn multi_season_rejection(
    file_info: Option<&ParsedEpisodeInfo>,
    series_type: SeriesType,
    path: &Path,
    episodes: &[&EpisodeView],
) -> Option<String> {
    let Some(file_info) = file_info.filter(|info| has_own_season(info, series_type)) else {
        return Some(
            "Unable to determine season of file in multi-season pack. Review file name or manually import"
                .to_owned(),
        );
    };
    if !is_absolute_only(file_info) {
        return None;
    }
    let season = folder_season(path)?;
    if episodes.iter().all(|episode| {
        episode.season_number == season || episode.scene_season_number == Some(season)
    }) {
        return None;
    }
    Some(format!(
        "File is in a season {season} folder, but its absolute episode number maps to a different season. Manually import"
    ))
}

/// Upstream's `HasOwnSeason`: a mini series' season 1 is only assumed.
fn has_own_season(info: &ParsedEpisodeInfo, series_type: SeriesType) -> bool {
    if info.is_daily() {
        return true;
    }
    if is_absolute_only(info) {
        return series_type == SeriesType::Anime;
    }
    !info.season_numbers.is_empty() && !info.is_mini_series
}

fn is_absolute_only(info: &ParsedEpisodeInfo) -> bool {
    info.is_absolute_numbering() && info.episode_numbers.is_empty()
}

/// Upstream's `GetFolderSeason`: the season of the nearest of the file's
/// [`MAX_FOLDER_DEPTH`] folders named for one, stopping at the pack's own
/// folder (one whose name spans several seasons): anything above it is
/// unrelated to the file.
fn folder_season(path: &Path) -> Option<i32> {
    for folder in path.ancestors().skip(1).take(MAX_FOLDER_DEPTH) {
        let Some(name) = folder.file_name() else {
            continue;
        };
        let name = name.to_string_lossy();
        if name.trim().is_empty() {
            continue;
        }
        if let Some(season) = parse_season_folder(&name) {
            return Some(season);
        }
        if parse_title(&name).is_some_and(|parsed| parsed.is_multi_season()) {
            return None;
        }
    }
    None
}

/// Upstream's `UnverifiedSceneNumberingSpecification`: XEM maps the
/// series episode by episode, but an episode's scene number was only
/// extrapolated from the mappings before it (D77), so the file may hold
/// another episode than the one it is matched to.
fn unverified_scene_numbering(episodes: &[&EpisodeView]) -> Option<String> {
    if episodes
        .iter()
        .any(|episode| episode.unverified_scene_numbering)
    {
        return Some(
            "This show has individual episode mappings on TheXEM but the mapping for this episode has not been confirmed yet by their administrators. TheXEM needs manual input."
                .to_owned(),
        );
    }
    None
}

/// Upstream's `AbsoluteEpisodeNumberSpecification`, once the anime naming
/// format is known to number episodes absolutely: an anime episode that
/// aired in the last day (or has no air date) without an absolute number
/// isn't imported yet. Airing is [`EpisodeView::aired_at`] (D25), as TMDB
/// gives dates without times; a temporary rejection, as a missing title's.
fn absolute_number_missing(
    series_type: SeriesType,
    episodes: &[&EpisodeView],
    now: DateTime<Utc>,
) -> Option<String> {
    if series_type != SeriesType::Anime {
        return None;
    }
    for episode in episodes {
        if episode
            .aired_at()
            .is_some_and(|aired| aired < now - chrono::Duration::days(1))
        {
            continue;
        }
        if episode.absolute_number.is_none() {
            return Some(
                "Episode does not have an absolute episode number and recently aired".to_owned(),
            );
        }
    }
    None
}

/// Upstream's `EpisodeTitleSpecification`: while the naming format names
/// the episode title, an episode that aired in the last 48 hours (or has
/// no air date) without a title, or titled "TBA", isn't imported yet.
/// "Only for Bulk Season Releases" applies it only when four or more
/// episodes of the season air at once (upstream counts the season by the
/// episode number, a slip; the season is used here). Airing is
/// [`EpisodeView::aired_at`]: TMDB gives dates without times (D25).
fn episode_title_missing(
    judge: &SeriesJudge,
    episode_ids: &[i32],
    now: DateTime<Utc>,
) -> Option<String> {
    let rule = judge.episode_title.as_ref()?;
    let episodes: Vec<&EpisodeView> = episode_ids
        .iter()
        .filter_map(|id| judge.episodes.get(id))
        .collect();
    let first = episodes.first()?;
    let naming_episodes: Vec<_> = episodes
        .iter()
        .map(|episode| crate::naming_inputs::naming_episode(episode))
        .collect();
    if !denkeeper_organizer::file_name_builder::requires_episode_title(
        &rule.naming,
        &crate::naming_inputs::naming_series(&judge.info),
        &naming_episodes,
    ) {
        return None;
    }
    let same_time = |episode: &EpisodeView| {
        episode.aired_at().is_none() || episode.aired_at() == first.aired_at()
    };
    if rule.bulk_only
        && first.aired_at().is_some()
        && episodes.iter().all(|episode| same_time(episode))
        && judge
            .episodes
            .values()
            .filter(|episode| episode.season_number == first.season_number && same_time(episode))
            .count()
            < 4
    {
        return None;
    }
    for episode in &episodes {
        if episode
            .aired_at()
            .is_some_and(|aired| aired < now - chrono::Duration::hours(48))
        {
            continue;
        }
        let title = episode.title.as_deref().unwrap_or_default();
        if title.trim().is_empty() {
            return Some("Episode does not have a title and recently aired".to_owned());
        }
        if title == "TBA" {
            return Some("Episode has a TBA title and recently aired".to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_matching::library::Entry;
    use denkeeper_matching::library::EpisodeContent;
    use denkeeper_matching::library::OrderingData;
    use denkeeper_matching::library::SeriesKind;

    /// Upstream's fixtures' multi-season pack.
    const PACK: &str = "Series.Title.S01-S03.1080p.BluRay.x264-RlsGrp";

    fn parsed(title: &str) -> ParsedEpisodeInfo {
        parse_title(title).unwrap_or_else(|| panic!("{title} doesn't parse"))
    }

    fn episode(id: i32, season: i32, number: i32) -> EpisodeView {
        EpisodeView {
            id,
            series_id: 1,
            title: None,
            overview: None,
            air_date: None,
            air_date_utc: None,
            runtime: None,
            finale_type: None,
            monitored: true,
            last_search_time: None,
            season_number: season,
            episode_number: number,
            absolute_number: None,
            tvdb_id: None,
            tmdb_id: None,
            episode_file_id: None,
            images: serde_json::Value::Array(Vec::new()),
            ratings: None,
            scene_season_number: None,
            scene_episode_number: None,
            scene_absolute_number: None,
            unverified_scene_numbering: false,
        }
    }

    /// The multi-season check for a file at `path` whose own name is
    /// `file_name` (upstream's `GivenFileName`), matched to `episodes`.
    fn multi_season(
        file_name: &str,
        series_type: SeriesType,
        path: &str,
        episodes: &[EpisodeView],
    ) -> Option<String> {
        let file_info = parse_title(file_name);
        let episodes: Vec<&EpisodeView> = episodes.iter().collect();
        multi_season_rejection(file_info.as_ref(), series_type, Path::new(path), &episodes)
    }

    #[test]
    fn a_multi_season_pack_is_the_downloads_or_the_folders() {
        let pack = parsed(PACK);
        let one_season = parsed("Series.Title.S01.1080p.BluRay.x264-RlsGrp");
        assert!(
            !in_multi_season_pack(Some(&one_season), None),
            "a one-season download isn't a multi-season pack"
        );
        assert!(
            in_multi_season_pack(Some(&pack), None),
            "the download's title spans seasons"
        );
        assert!(
            in_multi_season_pack(None, Some(&pack)),
            "the folder's name spans seasons"
        );
        assert!(!in_multi_season_pack(None, None), "nothing known, no pack");
    }

    #[test]
    fn a_file_of_a_multi_season_pack_needs_its_own_season() {
        let path = "/Test/Series.Title.S01-S03/Series.Title.S02E05.mkv";
        assert_eq!(
            multi_season(
                "Series.Title.S02E05.1080p.BluRay.x264-RlsGrp",
                SeriesType::Standard,
                path,
                &[episode(25, 2, 5)],
            ),
            None,
            "the file names its season"
        );
        let unparsed = multi_season_rejection(None, SeriesType::Standard, Path::new(path), &[]);
        assert_eq!(
            unparsed.as_deref().map(rejection_reason),
            Some(("multiSeason", false)),
            "a file whose name doesn't parse has no season: {unparsed:?}"
        );
        let mini = "Series.Title.E05.1080p.BluRay.x264-RlsGrp";
        assert!(
            parsed(mini).is_mini_series,
            "{mini} is read as a mini series"
        );
        let assumed = multi_season(mini, SeriesType::Standard, path, &[episode(15, 1, 5)]);
        assert_eq!(
            assumed.as_deref(),
            Some(
                "Unable to determine season of file in multi-season pack. Review file name or manually import"
            ),
            "a mini series' season 1 is only assumed"
        );
        assert_eq!(
            multi_season(
                "Series.Title.2024.03.05.1080p.WEB-DL.x264-RlsGrp",
                SeriesType::Daily,
                path,
                &[],
            ),
            None,
            "a date says the season"
        );
    }

    #[test]
    fn an_absolute_number_is_a_season_only_for_anime() {
        let path = "/Test/Series.Title.S01-S03/[RlsGrp] Series Title - 05 [1080p].mkv";
        let name = "[RlsGrp] Series Title - 05 [1080p]";
        let standard = multi_season(name, SeriesType::Standard, path, &[episode(15, 1, 5)]);
        assert!(
            standard.is_some(),
            "a standard series' absolute-numbered file has no season"
        );
        assert_eq!(
            multi_season(name, SeriesType::Anime, path, &[episode(15, 1, 5)]),
            None,
            "an anime file's absolute number places it"
        );
    }

    #[test]
    fn an_absolute_numbered_anime_file_must_map_to_its_season_folder() {
        for path in [
            "/Test/Series.Title.S01-S03/[RlsGrp] Series Title S2 [BD 1080p]/[RlsGrp] Series Title - 05 [1080p].mkv",
            "/Test/Series.Title.S01-S03/Season 2/[RlsGrp] Series Title - 05 [1080p].mkv",
            "/Test/Series.Title.S01-S03/Season 2/Disc 1/[RlsGrp] Series Title - 05 [1080p].mkv",
        ] {
            let found = multi_season(
                "[RlsGrp] Series Title - 05 [1080p]",
                SeriesType::Anime,
                path,
                &[episode(15, 1, 5)],
            );
            assert_eq!(
                found.as_deref(),
                Some(
                    "File is in a season 2 folder, but its absolute episode number maps to a different season. Manually import"
                ),
                "{path}"
            );
            assert_eq!(
                found.as_deref().map(rejection_reason),
                Some(("multiSeason", false)),
                "{path}"
            );
        }
        let in_season_2 =
            "/Test/Series.Title.S01-S03/Season 2/[RlsGrp] Series Title - 17 [1080p].mkv";
        let name = "[RlsGrp] Series Title - 17 [1080p]";
        assert_eq!(
            multi_season(name, SeriesType::Anime, in_season_2, &[episode(25, 2, 5)]),
            None,
            "mapped to the folder's season"
        );
        let mut scene = episode(117, 1, 17);
        scene.scene_season_number = Some(2);
        assert_eq!(
            multi_season(name, SeriesType::Anime, in_season_2, &[scene]),
            None,
            "mapped to the folder's season in the scene numbering"
        );
    }

    #[test]
    fn no_season_folder_is_looked_for_above_the_pack() {
        assert_eq!(
            multi_season(
                "[RlsGrp] Series Title - 05 [1080p]",
                SeriesType::Anime,
                "/Season 2/Series.Title.S01-S03/Disc 1/[RlsGrp] Series Title - 05 [1080p].mkv",
                &[episode(15, 1, 5)],
            ),
            None,
            "the pack's own folder ends the search"
        );
    }

    /// Season 1 of six episodes and season 2 of two, ids `season * 10 +
    /// episode`, in one aired ordering without absolute numbers (matching
    /// counts those in aired order).
    fn two_seasons() -> (SeriesLibrary, HashMap<i32, EpisodeView>) {
        let numbers: Vec<(i32, i32)> = (1..=6)
            .map(|number| (1, number))
            .chain((1..=2).map(|number| (2, number)))
            .collect();
        let entries: Vec<Entry> = numbers
            .iter()
            .map(|&(season, number)| Entry {
                episode_id: season * 10 + number,
                part: 0,
                season,
                episode: number,
                absolute: None,
            })
            .collect();
        let library = SeriesLibrary {
            series_id: 1,
            kind: SeriesKind::Standard,
            episodes: entries
                .iter()
                .map(|entry| EpisodeContent {
                    id: entry.episode_id,
                    title: None,
                    air_date: None,
                })
                .collect(),
            orderings: vec![OrderingData {
                id: 1,
                kind: "official".to_owned(),
                provider: "tmdb".to_owned(),
                name: "Aired".to_owned(),
                is_display: true,
                is_chosen: false,
                seasons: vec![(1, None), (2, None)],
                entries,
            }],
        };
        let views: HashMap<i32, EpisodeView> = numbers
            .iter()
            .map(|&(season, number)| {
                let id = season * 10 + number;
                (id, episode(id, season, number))
            })
            .collect();
        (library, views)
    }

    /// The folder check for a file and a folder named so, in
    /// [`two_seasons`].
    fn folder_check(file: Option<&str>, folder: Option<&str>) -> Option<String> {
        let (library, views) = two_seasons();
        let file = file.map(parsed);
        let folder = folder.map(parsed);
        unexpected_for_folder(&library, &views, file.as_ref(), folder.as_ref())
    }

    #[test]
    fn a_file_may_hold_what_its_folder_names() {
        let file = "Series.Title.S01E01.720p.HDTV-Sonarr";
        for folder in [
            "Series.Title.S01E01.720p.HDTV-Sonarr",
            "Series.Title.S01E01E02.720p.HDTV-Sonarr",
            "Series.Title.S01.720p.HDTV-Sonarr",
        ] {
            assert_eq!(folder_check(Some(file), Some(folder)), None, "{folder}");
        }
        assert_eq!(
            folder_check(
                Some("[RlsGrp] Series Title - 01 [1080p]"),
                Some("Series.Title.S01E01E02.720p.HDTV-Sonarr"),
            ),
            None,
            "an absolute number maps into a standard-numbered folder"
        );
        assert_eq!(
            folder_check(None, Some("Series.Title.S01E01.720p.HDTV-Sonarr")),
            None,
            "the file's name doesn't parse"
        );
        assert_eq!(
            folder_check(Some(file), None),
            None,
            "the folder's name doesn't parse"
        );
        assert_eq!(
            folder_check(Some(file), Some("Series.Title.S05.720p.HDTV-Sonarr")),
            None,
            "the folder's name maps to no episode"
        );
    }

    #[test]
    fn a_file_may_not_hold_what_its_folder_doesnt_name() {
        let folder = "Series.Title.S01E01.720p.HDTV-Sonarr";
        let found = folder_check(Some("Series.Title.S01E05.720p.HDTV-Sonarr"), Some(folder));
        assert_eq!(
            found,
            Some(format!(
                "Episode 1x05 was unexpected considering the {} folder name",
                parsed(folder).release_title
            )),
            "another episode"
        );
        assert_eq!(
            found.as_deref().map(rejection_reason),
            Some(("episodeUnexpected", false)),
            "upstream's reason"
        );
        let folder = "Series.Title.S01E01E02.720p.HDTV-Sonarr";
        let found = folder_check(
            Some("Series.Title.S01E05E06.720p.HDTV-Sonarr"),
            Some(folder),
        );
        assert_eq!(
            found,
            Some(format!(
                "Episodes 1x05, 1x06 were unexpected considering the {} folder name",
                parsed(folder).release_title
            )),
            "other episodes"
        );
        assert_eq!(
            found.as_deref().map(rejection_reason),
            Some(("episodeUnexpected", false)),
            "upstream's reason"
        );
        let other_season = Some("Series.Title.S02E01.720p.HDTV-Sonarr");
        for folder in [
            "Series.Title.S01.720p.HDTV-Sonarr",
            "Series.Title.S01E01E02.720p.HDTV-Sonarr",
        ] {
            assert!(
                folder_check(other_season, Some(folder)).is_some(),
                "an episode of another season than {folder}'s"
            );
        }
    }

    #[test]
    fn an_extrapolated_scene_number_needs_the_user() {
        let mapped = episode(11, 1, 1);
        let mut extrapolated = episode(12, 1, 2);
        extrapolated.unverified_scene_numbering = true;
        assert_eq!(
            unverified_scene_numbering(&[&mapped]),
            None,
            "a mapped episode"
        );
        let found = unverified_scene_numbering(&[&mapped, &extrapolated]);
        assert_eq!(
            found.as_deref(),
            Some(
                "This show has individual episode mappings on TheXEM but the mapping for this episode has not been confirmed yet by their administrators. TheXEM needs manual input."
            ),
            "one of the file's episodes is extrapolated"
        );
        assert_eq!(
            found.as_deref().map(rejection_reason),
            Some(("unverifiedSceneMapping", false)),
            "upstream's reason"
        );
    }

    #[test]
    fn a_recent_anime_episode_needs_an_absolute_number() {
        let now = Utc::now();
        let mut recent = episode(1, 1, 1);
        recent.air_date_utc = Some(now);
        let found = absolute_number_missing(SeriesType::Anime, &[&recent], now);
        assert_eq!(
            found.as_deref(),
            Some("Episode does not have an absolute episode number and recently aired"),
            "aired now without an absolute number"
        );
        assert_eq!(
            found.as_deref().map(rejection_reason),
            Some(("missingAbsoluteEpisodeNumber", true)),
            "upstream's reason"
        );
        assert_eq!(
            absolute_number_missing(SeriesType::Standard, &[&recent], now),
            None,
            "only anime is checked"
        );
        let undated = episode(2, 1, 2);
        let found = absolute_number_missing(SeriesType::Anime, &[&undated], now);
        assert!(found.is_some(), "no air date counts as recent");
        recent.absolute_number = Some(1);
        assert_eq!(
            absolute_number_missing(SeriesType::Anime, &[&recent], now),
            None,
            "numbered"
        );
    }

    #[test]
    fn an_older_anime_episode_needs_no_absolute_number() {
        let now = Utc::now();
        let mut aired = episode(1, 1, 1);
        aired.air_date_utc = Some(now - chrono::Duration::days(7));
        assert_eq!(
            absolute_number_missing(SeriesType::Anime, &[&aired], now),
            None,
            "aired a week ago"
        );
        let mut dated = episode(2, 1, 2);
        dated.air_date = Some((now - chrono::Duration::days(7)).date_naive());
        assert_eq!(
            absolute_number_missing(SeriesType::Anime, &[&dated], now),
            None,
            "an air date without a time is the start of that day (D25)"
        );
    }

    #[test]
    fn files_in_working_folders_are_still_unpacking() {
        let working = vec!["_UNPACK_".to_owned(), "_FAILED_".to_owned()];
        let path = |text: &str| std::path::PathBuf::from(text);
        assert!(
            unpacking(&path("/downloads/_UNPACK_Show.S01E01/show.mkv"), &working),
            "a file under a folder starting with a working prefix is still unpacking"
        );
        assert!(
            unpacking(&path("/downloads/Show/_FAILED_x/show.mkv"), &working),
            "a working folder deeper down counts too"
        );
        assert!(
            !unpacking(&path("/downloads/Show.S01E01/show.mkv"), &working),
            "a file in a plain folder is not unpacking"
        );
        assert!(
            !unpacking(&path("/downloads/_UNPACK_.mkv"), &working),
            "the file's own name doesn't count"
        );
        assert!(
            !unpacking(&path("/downloads/_UNPACK_x/show.mkv"), &[String::new()]),
            "an empty working-folder name matches nothing"
        );
    }

    #[test]
    fn only_not_an_upgrade_skips_make_a_download_wait() {
        let reasons = |list: &[&str]| {
            list.iter()
                .map(|text| (*text).to_owned())
                .collect::<Vec<_>>()
        };
        for skip in [
            "Not an upgrade for existing episode file(s). Existing quality: HDTV-720p. New Quality SDTV.",
            "Not an upgrade for existing movie file. Existing quality: Bluray-1080p. New Quality HDTV-1080p.",
            "Not a quality revision upgrade for existing episode file(s)",
            "Not a quality revision upgrade for existing movie file(s)",
            "Not a Custom Format upgrade for existing episode file(s). New: (0) do not improve on Existing: (10)",
        ] {
            assert!(not_an_upgrade(&reasons(&[skip])), "{skip}");
        }
        let others: [&[&str]; 5] = [
            &["Sample"],
            &["Movie file already imported at 2026-12-01 10:00:00"],
            &["Episode already imported from another file of this download"],
            &[
                "Sample",
                "Not a quality revision upgrade for existing movie file(s)",
            ],
            &[],
        ];
        for other in others {
            assert!(!not_an_upgrade(&reasons(other)), "{other:?}");
        }
    }

    #[test]
    fn messages_map_to_upstreams_reasons() {
        assert_eq!(rejection_reason("Sample"), ("sample", false));
        assert_eq!(
            rejection_reason("Not enough free space"),
            ("minimumFreeSpace", true)
        );
        assert_eq!(
            rejection_reason("Episode 1x02 was not found in the grabbed release: Show.S01E01"),
            ("episodeNotFoundInRelease", false)
        );
        assert_eq!(
            rejection_reason(
                "Not an upgrade for existing episode file(s). Existing quality: HDTV-720p. New Quality SDTV."
            ),
            ("notQualityUpgrade", false)
        );
        assert_eq!(rejection_reason("something new"), ("unknown", false));
    }
}
