//! Lidarr's `ImportDecisionMaker` (D177): music files read, identified
//! as library releases and judged by its import specifications, each
//! release first, then each of its files.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use denkeeper_db::music::{
    self, AlbumImportFacts, LibraryRelease, MusicHistoryEvent, MusicHistoryRow, TrackFileRow,
    TrackFileSelection,
};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::music_distance::{Distance, FileTrackInfo, LocalTrack, Penalty};
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use denkeeper_parser::music_title_parser::{
    ParsedAlbumInfo, parse_album_title, remove_file_extension,
};
use denkeeper_parser::quality::Revision;
use denkeeper_profiles::music_profiles::music_quality_model;
use denkeeper_profiles::quality_profile::QualityProfile;
use denkeeper_profiles::upgradable::ProperDownloadTypes;

use crate::import::import_decision::unpacking;
use crate::music_import::audio_tag::{MediaInfo, file_track_info, read_audio_tag};
use crate::music_import::fingerprint::Fingerprinting;
use crate::music_import::identification::{
    IdentificationConfig, IdentificationOverrides, IdentifiedRelease, country_name, identify_with,
};
use crate::music_search::music_release_search::music_profile;

/// Lidarr's `CloseAlbumMatchSpecification` thresholds, as distances.
const ALBUM_THRESHOLD: f64 = 0.20;
const TRACK_THRESHOLD: f64 = 0.40;

/// The download the files came from (Lidarr's `DownloadClientItem` as
/// the decisions read it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadSource {
    pub title: String,
    pub download_id: String,
}

/// Lidarr's `ImportDecisionMakerInfo` with its `ImportDecisionMakerConfig`.
#[derive(Debug, Clone, Default)]
pub struct MusicImportRequest {
    pub download: Option<DownloadSource>,
    /// The files' folder name, parsed.
    pub folder: Option<ParsedAlbumInfo>,
    pub overrides: IdentificationOverrides,
    pub identification: IdentificationConfig,
    /// Files new to the library (a download); otherwise files already in
    /// it, judged as Lidarr's rescan and manual import do.
    pub new_download: bool,
    /// The scene name may come from the download's title (Lidarr's
    /// `SceneSource`).
    pub scene_source: bool,
}

/// The settings the specifications read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicImportSettings {
    pub propers: ProperDownloadTypes,
    /// Bytes that must stay free after an import; `None` skips the check.
    pub minimum_free_space: Option<i64>,
    /// Folder name prefixes a client is still writing in.
    pub working_folders: Vec<String>,
    /// AcoustID with the user's key, when there is one (19k).
    pub fingerprinting: Option<Fingerprinting>,
}

/// A file decided on (Lidarr's `LocalTrack`).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicImportFile {
    pub path: String,
    /// Bytes.
    pub size: i64,
    pub modified: DateTime<Utc>,
    pub info: FileTrackInfo,
    /// The file's own (Lidarr's `AggregateQuality` always finds the
    /// tags' quality, `Unknown` at worst).
    pub quality: MusicQualityModel,
    pub media_info: MediaInfo,
    /// The download's, else the folder's (Lidarr's
    /// `AggregateReleaseGroup`; tags carry none).
    pub release_group: Option<String>,
    pub scene_name: Option<String>,
    /// Already where it is in the library (Lidarr's `ExistingFile`).
    pub existing: bool,
    /// A library file of the album that identification counted with the
    /// files (Lidarr's `AdditionalFile`).
    pub additional: bool,
}

/// A file's decision (Lidarr's `ImportDecision<LocalTrack>`).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicImportDecision {
    pub file: MusicImportFile,
    pub artist_id: Option<i32>,
    pub album_id: Option<i32>,
    pub release_id: Option<i32>,
    /// The track it was mapped to; empty when none.
    pub track_ids: Vec<i32>,
    /// The file's distance to its track.
    pub distance: Option<Distance>,
    /// Empty when approved.
    pub rejections: Vec<String>,
}

impl MusicImportDecision {
    #[must_use]
    pub fn approved(&self) -> bool {
        self.rejections.is_empty()
    }
}

/// What the specifications read of a matched album.
#[derive(Debug, Clone)]
pub struct AlbumJudge {
    pub facts: AlbumImportFacts,
    /// The album's track files.
    pub files: Vec<TrackFileRow>,
    /// The artist's quality profile.
    pub profile: QualityProfile,
    /// The album's history, newest first.
    pub history: Vec<MusicHistoryRow>,
    /// The artist's folder is in a music root folder.
    pub in_root_folder: bool,
    /// Bytes free where the artist's folder is; `None` when unknown.
    pub free_space: Option<i64>,
}

impl AlbumJudge {
    fn monitored_release(&self, spec: &str) -> Result<i32, String> {
        self.facts
            .releases
            .iter()
            .find(|(_, monitored)| *monitored)
            .map(|(id, _)| *id)
            // Lidarr's `Single` throws, caught as the specification's
            // rejection.
            .ok_or_else(|| format!("{spec}: Sequence contains no matching element"))
    }

    fn file(&self, id: i32) -> Option<&TrackFileRow> {
        self.files.iter().find(|file| file.id == id)
    }

    fn release_tracks(&self, release_id: i32) -> impl Iterator<Item = &(i32, i32, Option<i32>)> {
        self.facts
            .tracks
            .iter()
            .filter(move |(_, release, _)| *release == release_id)
    }
}

/// A stored file's quality.
#[must_use]
pub fn stored_quality(file: &TrackFileRow) -> MusicQualityModel {
    MusicQualityModel {
        quality: MusicQuality::find_by_id(file.quality_id).unwrap_or(MusicQuality::UNKNOWN),
        revision: Revision {
            version: i32::from(file.revision_version),
            real: i32::from(file.revision_real),
            is_repack: file.revision_is_repack,
        },
        ..MusicQualityModel::default()
    }
}

/// .NET's `P1` and `P0` as the invariant culture writes them.
fn percent(value: f64, decimals: usize) -> String {
    format!("{:.decimals$} %", value * 100.0)
}

/// Lidarr's `QualityModel.ToString`.
fn quality_text(quality: &MusicQualityModel) -> String {
    let mut text = format!("{} v{}", quality.quality.name, quality.revision.version);
    if quality.revision.real > 0 {
        text.push_str(&format!(" Real:{}", quality.revision.real));
    }
    text
}

/// Lidarr's `ParsedTrackInfo.ToString`.
fn track_info_text(info: &FileTrackInfo, quality: &MusicQualityModel) -> String {
    let tracks = if info.track_numbers.is_empty() {
        "[Unknown Track]".to_owned()
    } else {
        info.track_numbers
            .iter()
            .map(|number| format!("{number:02}"))
            .collect::<Vec<_>>()
            .join("-")
    };
    format!(
        "{} - {} - {}:{tracks} {}: {}",
        info.artist_title.as_deref().unwrap_or_default(),
        info.album_title.as_deref().unwrap_or_default(),
        info.disc_number,
        info.title.as_deref().unwrap_or_default(),
        quality_text(quality)
    )
}

/// Lidarr's `LocalAlbumRelease.ToString`: the files' folders.
fn folders_text(files: &[MusicImportFile]) -> String {
    let mut folders: Vec<String> = Vec::new();
    for file in files {
        let folder = Path::new(&file.path)
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    format!("[{}]", folders.join(", "))
}

/// One release with its files as the specifications judge it.
#[derive(Debug, Clone)]
pub struct ReleaseCase<'a> {
    pub release: &'a LibraryRelease,
    pub files: &'a [MusicImportFile],
    /// Each file's track and distance, by file.
    pub mapped: &'a [Option<(i32, Distance)>],
    pub distance: &'a Distance,
    /// Files with no track; tracks with no file.
    pub unmatched_files: usize,
    pub missing_tracks: usize,
}

/// Lidarr's release specifications, in its order; the rejections.
#[must_use]
pub fn release_rejections(
    judge: &AlbumJudge,
    case: &ReleaseCase<'_>,
    new_download: bool,
    download_id: Option<&str>,
) -> Vec<String> {
    let checks = [
        album_upgrade(judge, case),
        already_imported(judge, case.release.id, download_id),
        artist_path_in_root_folder(judge),
        close_album_match(case, new_download),
        more_tracks(judge, case),
        no_missing_or_unmatched(case, new_download),
        release_wanted(judge, case.release.id),
    ];
    checks.into_iter().filter_map(Result::err).collect()
}

/// Lidarr's `AlbumUpgradeSpecification`: changing to another release, the
/// lowest new quality may not be below the current release's lowest.
fn album_upgrade(judge: &AlbumJudge, case: &ReleaseCase<'_>) -> Result<(), String> {
    let current = judge.monitored_release("AlbumUpgradeSpecification")?;
    if case.release.id == current {
        return Ok(());
    }
    let compare = |left: &MusicQualityModel, right: &MusicQualityModel| {
        judge
            .profile
            .compare_models(&music_quality_model(left), &music_quality_model(right))
    };
    let Some(new_min) = case
        .files
        .iter()
        .map(|file| file.quality)
        .min_by(|left, right| compare(left, right))
    else {
        return Ok(());
    };
    let existing_min = judge
        .release_tracks(current)
        .filter_map(|(_, _, file)| file.and_then(|id| judge.file(id)))
        .map(stored_quality)
        .min_by(|left, right| compare(left, right));
    match existing_min {
        Some(existing) if compare(&existing, &new_min) == Ordering::Greater => {
            Err("Not an upgrade for existing album file(s)".to_owned())
        }
        _ => Ok(()),
    }
}

/// Lidarr's `AlreadyImportedSpecification`: a download imported for the
/// album since it was last grabbed isn't imported again.
fn already_imported(
    judge: &AlbumJudge,
    release_id: i32,
    download_id: Option<&str>,
) -> Result<(), String> {
    let Some(download_id) = download_id else {
        return Ok(());
    };
    if !judge
        .release_tracks(release_id)
        .any(|(_, _, file)| file.is_some())
    {
        return Ok(());
    }
    let of_download = |event: MusicHistoryEvent| {
        judge
            .history
            .iter()
            .find(|row| row.download_id.as_deref() == Some(download_id) && row.event_type == event)
    };
    let Some(imported) = of_download(MusicHistoryEvent::DownloadImported) else {
        return Ok(());
    };
    match of_download(MusicHistoryEvent::Grabbed) {
        Some(grabbed) if grabbed.date >= imported.date => Ok(()),
        _ => Err(format!(
            "Album already imported at {}",
            imported.date.format("%Y-%m-%d %H:%M:%S")
        )),
    }
}

/// Lidarr's `ArtistPathInRootFolderSpecification`.
fn artist_path_in_root_folder(judge: &AlbumJudge) -> Result<(), String> {
    if judge.in_root_folder {
        Ok(())
    } else {
        Err(format!(
            "Destination folder {} is not in a Root Folder",
            judge.facts.artist_path
        ))
    }
}

/// Lidarr's `CloseAlbumMatchSpecification`: a new download must be close
/// as an album and in its worst track; files already in the library only
/// as an album, missing and unmatched tracks aside.
fn close_album_match(case: &ReleaseCase<'_>, new_download: bool) -> Result<(), String> {
    let distance = if new_download {
        case.distance.normalized_distance()
    } else {
        case.distance
            .normalized_excluding(&[Penalty::MissingTracks, Penalty::UnmatchedTracks])
    };
    if distance > ALBUM_THRESHOLD {
        return Err(format!(
            "Album match is not close enough: {} vs {} {}",
            percent(1.0 - distance, 1),
            percent(1.0 - ALBUM_THRESHOLD, 0),
            case.distance.reasons()
        ));
    }
    if !new_download {
        return Ok(());
    }
    let worst = case
        .mapped
        .iter()
        .flatten()
        .map(|(_, distance)| distance)
        .max_by(|left, right| {
            left.normalized_distance()
                .total_cmp(&right.normalized_distance())
        });
    let Some(worst) = worst else {
        return Err("No tracks matched".to_owned());
    };
    let track = worst.normalized_distance();
    if track > TRACK_THRESHOLD {
        return Err(format!(
            "Worst track match: {} vs {} {}",
            percent(1.0 - track, 1),
            percent(1.0 - TRACK_THRESHOLD, 0),
            worst.reasons()
        ));
    }
    Ok(())
}

/// Lidarr's `MoreTracksSpecification`: another release must have as many
/// files as the current one has tracks with files.
fn more_tracks(judge: &AlbumJudge, case: &ReleaseCase<'_>) -> Result<(), String> {
    let current = judge.monitored_release("MoreTracksSpecification")?;
    let existing = judge
        .release_tracks(current)
        .filter(|(_, _, file)| file.is_some())
        .count();
    if case.release.id != current && case.files.len() < existing {
        return Err("Has fewer tracks than existing release".to_owned());
    }
    Ok(())
}

/// Lidarr's `NoMissingOrUnmatchedTracksSpecification`, for new downloads.
fn no_missing_or_unmatched(case: &ReleaseCase<'_>, new_download: bool) -> Result<(), String> {
    if new_download && case.unmatched_files > 0 {
        return Err("Has unmatched tracks".to_owned());
    }
    if new_download && case.missing_tracks > 0 {
        return Err("Has missing tracks".to_owned());
    }
    Ok(())
}

/// Lidarr's `ReleaseWantedSpecification`.
fn release_wanted(judge: &AlbumJudge, release_id: i32) -> Result<(), String> {
    let monitored = judge
        .facts
        .releases
        .iter()
        .any(|(id, monitored)| *id == release_id && *monitored);
    if monitored || judge.facts.any_release_ok {
        Ok(())
    } else {
        Err("Album release not requested".to_owned())
    }
}

/// Lidarr's track specifications, in its order, for a file mapped to
/// `track_id`; the rejections.
#[must_use]
pub fn track_rejections(
    judge: &AlbumJudge,
    settings: &MusicImportSettings,
    file: &MusicImportFile,
    track_id: i32,
    distance: &Distance,
) -> Vec<String> {
    let mut rejections = Vec::new();
    // CloseTrackMatchSpecification.
    let track = distance.normalized_distance();
    if track > TRACK_THRESHOLD {
        rejections.push(format!(
            "Track match is not close enough: {} vs {} {}",
            percent(1.0 - track, 1),
            percent(1.0 - TRACK_THRESHOLD, 0),
            distance.reasons()
        ));
    }
    // FreeSpaceSpecification.
    if !file.existing
        && let Some(minimum) = settings.minimum_free_space
        && let Some(free) = judge.free_space
        && free < file.size.saturating_add(minimum)
    {
        rejections.push("Not enough free space".to_owned());
    }
    // NotUnpackingSpecification.
    if !file.existing && unpacking(Path::new(&file.path), &settings.working_folders) {
        rejections.push("File is still being unpacked".to_owned());
    }
    // SameTracksImportSpecification: a file holding the track holds no
    // other.
    let holding = judge
        .facts
        .tracks
        .iter()
        .find(|(id, _, _)| *id == track_id)
        .and_then(|(_, _, file)| *file);
    if let Some(holding) = holding
        && judge
            .facts
            .tracks
            .iter()
            .any(|(id, _, file)| *file == Some(holding) && *id != track_id)
    {
        rejections
            .push("Track file on disk contains more tracks than this file contains".to_owned());
    }
    // UpgradeSpecification.
    if let Some(stored) = holding.and_then(|id| judge.file(id)) {
        let current = stored_quality(stored);
        let compare =
            judge
                .profile
                .compare_qualities(file.quality.quality.id, current.quality.id, false);
        if compare == Ordering::Less {
            rejections.push(format!(
                "Not an upgrade for existing track file(s). New Quality is {}",
                file.quality.quality.name
            ));
        } else if compare == Ordering::Equal
            && settings.propers != ProperDownloadTypes::DoNotPrefer
            && file.quality.revision < current.revision
        {
            rejections.push("Not an upgrade for existing track file(s)".to_owned());
        }
    }
    rejections
}

/// Lidarr's `GetImportDecisions`: the files read, identified, and judged
/// release by release; files of the same album in several releases keep
/// only the accepted release with the most files.
///
/// # Errors
/// The database's.
pub async fn music_import_decisions(
    pool: &PgPool,
    paths: Vec<PathBuf>,
    request: &MusicImportRequest,
    settings: &MusicImportSettings,
    current_year: i32,
) -> Result<Vec<MusicImportDecision>, sqlx::Error> {
    let download_info = request
        .download
        .as_ref()
        .and_then(|download| parse_album_title(&download.title));
    let (mut files, mut decisions) = read_files(paths, request, download_info.as_ref()).await;
    for file in &mut files {
        file.existing = !request.new_download;
    }
    let tracks: Vec<LocalTrack> = files
        .iter()
        .map(|file| LocalTrack {
            path: file.path.clone(),
            info: file.info.clone(),
            ..LocalTrack::default()
        })
        .collect();
    let acoustid = settings
        .fingerprinting
        .as_ref()
        .filter(|fingerprinting| fingerprinting.allow.allows(request.new_download))
        .map(|fingerprinting| &*fingerprinting.client);
    let releases = identify_with(
        pool,
        tracks,
        request.overrides,
        request.identification,
        current_year,
        acoustid,
    )
    .await?;
    let roots = music::music_root_folders(pool).await?;
    let profiles = music::music_quality_profiles(pool).await?;
    let definitions = music::music_quality_definitions(pool).await?;
    let download_id = request
        .download
        .as_ref()
        .map(|download| download.download_id.as_str());

    // Lidarr's `GroupBy` on the album: first seen first.
    let mut albums: Vec<(Option<i32>, Vec<IdentifiedRelease>)> = Vec::new();
    for release in releases {
        let album = release.release.as_ref().map(|found| found.album_id);
        match albums.iter_mut().find(|(id, _)| *id == album) {
            Some((_, group)) => group.push(release),
            None => albums.push((album, vec![release])),
        }
    }
    for (album_id, releases) in albums {
        let judge = match album_id {
            Some(album_id) => load_judge(pool, album_id, &roots, &profiles, &definitions).await?,
            None => None,
        };
        let mut judged: Vec<(Vec<MusicImportFile>, IdentifiedRelease, Vec<String>)> = Vec::new();
        for release in releases {
            let release_files: Vec<MusicImportFile> = release
                .files
                .iter()
                .map(|identified| {
                    files
                        .iter()
                        .find(|file| file.path == identified.track.path)
                        .cloned()
                        .unwrap_or_else(|| additional_file(judge.as_ref(), &identified.track))
                })
                .collect();
            let rejections = match (&release.release, &judge) {
                (Some(found), Some(judge)) => {
                    let mapped: Vec<Option<(i32, Distance)>> = release
                        .files
                        .iter()
                        .map(|file| file.mapped.clone())
                        .collect();
                    let case = ReleaseCase {
                        release: found,
                        files: &release_files,
                        mapped: &mapped,
                        distance: &release.distance,
                        unmatched_files: release
                            .mapping
                            .as_ref()
                            .map_or(0, |mapping| mapping.local_extra.len()),
                        missing_tracks: release
                            .mapping
                            .as_ref()
                            .map_or(0, |mapping| mapping.mb_extra.len()),
                    };
                    release_rejections(judge, &case, request.new_download, download_id)
                }
                (Some(_), None) => vec!["Album is no longer in the library".to_owned()],
                (None, _) => vec![format!(
                    "Couldn't find similar album for {}",
                    folders_text(&release_files)
                )],
            };
            judged.push((release_files, release, rejections));
        }
        // Several accepted releases of one album: the one with the most
        // files stays (a stable sort, as `OrderByDescending`).
        let mut accepted: Vec<usize> = (0..judged.len())
            .filter(|index| judged[*index].2.is_empty())
            .collect();
        accepted.sort_by_key(|index| std::cmp::Reverse(judged[*index].0.len()));
        for index in accepted.into_iter().skip(1) {
            judged[index]
                .2
                .push("Multiple versions of an album not supported".to_owned());
        }
        for (release_files, release, rejections) in judged {
            for (file, identified) in release_files.into_iter().zip(&release.files) {
                let ids = release.release.as_ref();
                let mut decision = MusicImportDecision {
                    artist_id: ids.map(|found| found.artist_id),
                    album_id: ids.map(|found| found.album_id),
                    release_id: ids.map(|found| found.id),
                    track_ids: identified.mapped.iter().map(|(track, _)| *track).collect(),
                    distance: identified
                        .mapped
                        .as_ref()
                        .map(|(_, distance)| distance.clone()),
                    rejections: rejections.clone(),
                    file,
                };
                if decision.rejections.is_empty() {
                    decision.rejections = match (&identified.mapped, &judge) {
                        (Some((track, distance)), Some(judge)) => {
                            track_rejections(judge, settings, &decision.file, *track, distance)
                        }
                        _ => vec![format!(
                            "Couldn't parse track from: {}",
                            track_info_text(&decision.file.info, &decision.file.quality)
                        )],
                    };
                }
                decisions.push(decision);
            }
        }
    }
    Ok(decisions)
}

/// A library file identification added, from its row (Lidarr's
/// `ToLocalTrack`: the stored quality, and the media info its tags
/// give, kept with the row).
fn additional_file(judge: Option<&AlbumJudge>, track: &LocalTrack) -> MusicImportFile {
    let stored = judge.and_then(|judge| judge.files.iter().find(|file| file.path == track.path));
    MusicImportFile {
        path: track.path.clone(),
        size: stored.map_or(0, |file| file.size),
        modified: stored.map_or_else(Utc::now, |file| file.modified),
        info: track.info.clone(),
        quality: stored.map(stored_quality).unwrap_or_default(),
        media_info: stored.map_or_else(MediaInfo::default, |file| {
            MediaInfo::from_json(&file.media_info)
        }),
        release_group: stored.and_then(|file| file.release_group.clone()),
        scene_name: stored.and_then(|file| file.scene_name.clone()),
        existing: true,
        additional: true,
    }
}

/// Lidarr's `GetLocalTracks` and `Augment`: each file's size, date,
/// tags, quality, release group and scene name; a file that can't be
/// read is rejected.
async fn read_files(
    paths: Vec<PathBuf>,
    request: &MusicImportRequest,
    download: Option<&ParsedAlbumInfo>,
) -> (Vec<MusicImportFile>, Vec<MusicImportDecision>) {
    let release_group = download
        .and_then(|info| info.release_group.clone())
        .filter(|group| !group.trim().is_empty())
        .or_else(|| {
            request
                .folder
                .as_ref()
                .and_then(|info| info.release_group.clone())
                .filter(|group| !group.trim().is_empty())
        });
    // Lidarr's `SceneNameCalculator`: a file's or folder's own name is
    // never a scene title for its `SceneChecker` (D177).
    let scene_name = download
        .filter(|info| request.scene_source && !info.discography)
        .map(|info| remove_file_extension(&info.release_title));
    let read = tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .map(|path| {
                let metadata = std::fs::metadata(&path).ok();
                let tag = metadata.as_ref().map(|_| read_audio_tag(&path));
                (path, metadata, tag)
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    let mut files = Vec::new();
    let mut rejected = Vec::new();
    for (path, metadata, tag) in read {
        let path = path.to_string_lossy().into_owned();
        let (Some(metadata), Some(tag)) = (metadata, tag) else {
            rejected.push(MusicImportDecision {
                file: MusicImportFile {
                    path,
                    size: 0,
                    modified: Utc::now(),
                    info: FileTrackInfo::default(),
                    quality: MusicQualityModel::default(),
                    media_info: MediaInfo::default(),
                    release_group: None,
                    scene_name: None,
                    existing: !request.new_download,
                    additional: false,
                },
                artist_id: None,
                album_id: None,
                release_id: None,
                track_ids: Vec::new(),
                distance: None,
                rejections: vec!["Unexpected error processing file".to_owned()],
            });
            continue;
        };
        files.push(MusicImportFile {
            path,
            size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
            modified: metadata
                .modified()
                .map_or_else(|_| Utc::now(), DateTime::<Utc>::from),
            info: file_track_info(&tag, country_name),
            quality: tag.quality,
            media_info: tag.media_info.clone(),
            release_group: release_group.clone(),
            scene_name: scene_name.clone(),
            existing: false,
            additional: false,
        });
    }
    (files, rejected)
}

/// A file read as the decisions read one (size, date, tags, quality and
/// media info), for a file whose match the user gives; `None` when it
/// can't be read. Blocking.
pub(crate) fn read_music_file(path: &Path) -> Option<MusicImportFile> {
    let metadata = std::fs::metadata(path).ok()?;
    let tag = read_audio_tag(path);
    Some(MusicImportFile {
        path: path.to_string_lossy().into_owned(),
        size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
        modified: metadata
            .modified()
            .map_or_else(|_| Utc::now(), DateTime::<Utc>::from),
        info: file_track_info(&tag, country_name),
        quality: tag.quality,
        media_info: tag.media_info.clone(),
        release_group: None,
        scene_name: None,
        existing: false,
        additional: false,
    })
}

/// Loads what the specifications read of `album_id`; `None` when it's
/// gone.
async fn load_judge(
    pool: &PgPool,
    album_id: i32,
    roots: &[music::MusicRootFolder],
    profiles: &[music::MusicQualityProfileRow],
    definitions: &[music::MusicQualityDefinitionRow],
) -> Result<Option<AlbumJudge>, sqlx::Error> {
    let Some(facts) = music::album_import_facts(pool, album_id).await? else {
        return Ok(None);
    };
    let profile_row = profiles
        .iter()
        .find(|profile| profile.id == facts.quality_profile_id)
        .ok_or(sqlx::Error::RowNotFound)?;
    let files = music::track_files(pool, &TrackFileSelection::Albums(vec![album_id])).await?;
    let history = music::album_history_of(pool, album_id, None).await?;
    let artist_path = Path::new(&facts.artist_path);
    let in_root_folder = roots.iter().any(|root| artist_path.starts_with(&root.path));
    // Lidarr checks the space of the artist folder's parent.
    let free_space = {
        let folder = artist_path
            .parent()
            .unwrap_or(artist_path)
            .to_string_lossy()
            .into_owned();
        crate::blocking::run("free space", move || crate::disk::free_space(&folder))
            .await
            .flatten()
    };
    Ok(Some(AlbumJudge {
        profile: music_profile(profile_row, definitions),
        facts,
        files,
        history,
        in_root_folder,
        free_space,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_matching::music_distance::CandidateRelease;
    use denkeeper_profiles::music_profiles::MusicProfileItem;
    use denkeeper_profiles::music_profiles::music_as_quality_profile;

    fn quality(quality: MusicQuality) -> MusicQualityModel {
        MusicQualityModel {
            quality,
            ..MusicQualityModel::default()
        }
    }

    fn profile() -> QualityProfile {
        let items: Vec<MusicProfileItem> = [
            MusicQuality::MP3_192,
            MusicQuality::MP3_320,
            MusicQuality::FLAC,
        ]
        .iter()
        .map(|quality| MusicProfileItem {
            id: 0,
            name: None,
            quality: Some(quality.id),
            items: Vec::new(),
            allowed: true,
        })
        .collect();
        music_as_quality_profile(
            1,
            "Any",
            true,
            MusicQuality::FLAC.id,
            &items,
            (0, 0, 0),
            &[],
            &|_| (None, None, None),
        )
    }

    fn stored(id: i32, quality: MusicQuality) -> TrackFileRow {
        TrackFileRow {
            id,
            artist_id: Some(1),
            album_id: Some(1),
            path: format!("/music/Artist/Album/{id}.flac"),
            size: 10,
            modified: Utc::now(),
            date_added: Utc::now(),
            original_file_path: None,
            scene_name: None,
            release_group: None,
            quality_id: quality.id,
            revision_version: 1,
            revision_real: 0,
            revision_is_repack: false,
            indexer_flags: 0,
            media_info: serde_json::json!({}),
            track_ids: Vec::new(),
        }
    }

    /// Release 10 monitored with tracks 1 and 2 (1 in file 5, MP3-320),
    /// release 20 with tracks 3 and 4.
    fn judge() -> AlbumJudge {
        AlbumJudge {
            facts: AlbumImportFacts {
                album_id: 1,
                artist_id: 1,
                artist_path: "/music/Artist".to_owned(),
                quality_profile_id: 1,
                any_release_ok: false,
                releases: vec![(10, true), (20, false)],
                tracks: vec![
                    (1, 10, Some(5)),
                    (2, 10, None),
                    (3, 20, None),
                    (4, 20, None),
                ],
            },
            files: vec![stored(5, MusicQuality::MP3_320)],
            profile: profile(),
            history: Vec::new(),
            in_root_folder: true,
            free_space: None,
        }
    }

    fn file(quality_of: MusicQuality) -> MusicImportFile {
        MusicImportFile {
            path: "/downloads/Album/01.flac".to_owned(),
            size: 100,
            modified: Utc::now(),
            info: FileTrackInfo::default(),
            quality: quality(quality_of),
            media_info: MediaInfo::default(),
            release_group: None,
            scene_name: None,
            existing: false,
            additional: false,
        }
    }

    fn release(id: i32) -> LibraryRelease {
        LibraryRelease {
            id,
            album_id: 1,
            artist_id: 1,
            track_ids: Vec::new(),
            release: CandidateRelease::default(),
        }
    }

    fn settings() -> MusicImportSettings {
        MusicImportSettings {
            propers: ProperDownloadTypes::PreferAndUpgrade,
            minimum_free_space: Some(50),
            working_folders: vec!["_UNPACK_".to_owned()],
            fingerprinting: None,
        }
    }

    #[test]
    fn another_release_must_not_lower_quality_or_tracks_and_be_wanted() {
        let judge = judge();
        let other = release(20);
        let files = [file(MusicQuality::MP3_192)];
        let mapped = [Some((3, Distance::new()))];
        let distance = Distance::new();
        let case = ReleaseCase {
            release: &other,
            files: &files,
            mapped: &mapped,
            distance: &distance,
            unmatched_files: 0,
            missing_tracks: 1,
        };
        assert_eq!(
            release_rejections(&judge, &case, true, None),
            [
                "Not an upgrade for existing album file(s)",
                "Has missing tracks",
                "Album release not requested",
            ]
        );
        let files = [file(MusicQuality::FLAC)];
        let case = ReleaseCase {
            files: &files,
            missing_tracks: 0,
            ..case
        };
        assert_eq!(
            release_rejections(&judge, &case, true, None),
            ["Album release not requested"]
        );
        let current = release(10);
        let case = ReleaseCase {
            release: &current,
            files: &[],
            mapped: &[],
            ..case
        };
        assert_eq!(
            release_rejections(&judge, &case, false, None),
            Vec::<String>::new(),
            "existing files need no tracks matched"
        );
        assert_eq!(
            release_rejections(&judge, &case, true, None),
            ["No tracks matched"]
        );
    }

    #[test]
    fn far_matches_are_rejected_with_their_reasons() {
        let judge = judge();
        let current = release(10);
        let mut far = Distance::new();
        far.add(Penalty::Album, 1.0);
        far.add(Penalty::Year, 0.0);
        let files = [file(MusicQuality::FLAC)];
        let mapped = [Some((2, Distance::new()))];
        let case = ReleaseCase {
            release: &current,
            files: &files,
            mapped: &mapped,
            distance: &far,
            unmatched_files: 0,
            missing_tracks: 0,
        };
        assert_eq!(
            release_rejections(&judge, &case, true, None),
            ["Album match is not close enough: 25.0 % vs 80 % [album]"]
        );
        assert_eq!(
            track_rejections(&judge, &settings(), &files[0], 2, &far),
            ["Track match is not close enough: 25.0 % vs 60 % [album]"]
        );
    }

    #[test]
    fn a_download_imported_since_its_grab_is_not_imported_again() {
        let mut judge = judge();
        let row = |event: MusicHistoryEvent, minutes: i64| MusicHistoryRow {
            id: 0,
            artist_id: 1,
            album_id: Some(1),
            track_id: None,
            event_type: event,
            date: DateTime::from_timestamp(1_800_000_000 + minutes * 60, 0).unwrap(),
            quality_id: 0,
            revision_version: 1,
            revision_real: 0,
            revision_is_repack: false,
            source_title: String::new(),
            download_id: Some("abc".to_owned()),
            data: serde_json::json!({}),
        };
        assert_eq!(already_imported(&judge, 10, Some("abc")), Ok(()));
        judge.history = vec![
            row(MusicHistoryEvent::DownloadImported, 5),
            row(MusicHistoryEvent::Grabbed, 0),
        ];
        assert_eq!(
            already_imported(&judge, 10, Some("abc")),
            Err("Album already imported at 2027-01-15 08:05:00".to_owned())
        );
        assert_eq!(
            already_imported(&judge, 20, Some("abc")),
            Ok(()),
            "no files yet"
        );
        assert_eq!(already_imported(&judge, 10, None), Ok(()));
        judge.history.insert(0, row(MusicHistoryEvent::Grabbed, 9));
        assert_eq!(
            already_imported(&judge, 10, Some("abc")),
            Ok(()),
            "grabbed again"
        );
    }

    #[test]
    fn track_files_must_upgrade_have_space_and_be_unpacked() {
        let mut judge = judge();
        let settings = settings();
        let none = Distance::new();
        assert_eq!(
            track_rejections(&judge, &settings, &file(MusicQuality::MP3_192), 1, &none),
            ["Not an upgrade for existing track file(s). New Quality is MP3-192"]
        );
        assert!(
            track_rejections(&judge, &settings, &file(MusicQuality::FLAC), 1, &none).is_empty(),
            "FLAC is an upgrade on the MP3 on disk: {:?}",
            track_rejections(&judge, &settings, &file(MusicQuality::FLAC), 1, &none)
        );
        let mut lower_revision = file(MusicQuality::MP3_320);
        lower_revision.quality.revision.version = 0;
        assert_eq!(
            track_rejections(&judge, &settings, &lower_revision, 1, &none),
            ["Not an upgrade for existing track file(s)"]
        );
        judge.free_space = Some(120);
        let mut unpacking = file(MusicQuality::FLAC);
        unpacking.path = "/downloads/_UNPACK_Album/01.flac".to_owned();
        assert_eq!(
            track_rejections(&judge, &settings, &unpacking, 2, &none),
            ["Not enough free space", "File is still being unpacked"]
        );
        unpacking.existing = true;
        assert!(
            track_rejections(&judge, &settings, &unpacking, 2, &none).is_empty(),
            "a file already in the library skips the space and unpacking checks: {:?}",
            track_rejections(&judge, &settings, &unpacking, 2, &none)
        );
        judge.free_space = None;
        judge.facts.tracks[1].2 = Some(5);
        assert_eq!(
            track_rejections(&judge, &settings, &file(MusicQuality::FLAC), 1, &none),
            ["Track file on disk contains more tracks than this file contains"]
        );
    }

    #[test]
    fn texts_are_lidarrs() {
        let mut model = quality(MusicQuality::FLAC);
        assert_eq!(quality_text(&model), "FLAC v1");
        model.revision.real = 1;
        assert_eq!(quality_text(&model), "FLAC v1 Real:1");
        let info = FileTrackInfo {
            artist_title: Some("Artist".to_owned()),
            album_title: Some("Album".to_owned()),
            title: Some("Song".to_owned()),
            track_numbers: vec![3],
            disc_number: 1,
            ..FileTrackInfo::default()
        };
        assert_eq!(
            track_info_text(&info, &quality(MusicQuality::MP3_320)),
            "Artist - Album - 1:03 Song: MP3-320 v1"
        );
        let mut second = file(MusicQuality::FLAC);
        second.path = "/downloads/Other/02.flac".to_owned();
        assert_eq!(
            folders_text(&[file(MusicQuality::FLAC), file(MusicQuality::FLAC), second]),
            "[/downloads/Album, /downloads/Other]"
        );
    }
}
