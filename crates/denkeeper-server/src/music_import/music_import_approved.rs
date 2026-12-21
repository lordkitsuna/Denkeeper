//! Lidarr's `ImportApprovedTracks` with its `UpgradeMediaFileService`
//! and `TrackFileMovingService` (D177): approved files put in the
//! library under their names, the files they replace recycled, the
//! track files recorded with their history. Files are placed under a
//! temporary name, recorded, then named (D28).

use std::cmp::{Ordering, Reverse};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{NaiveTime, Utc};
use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::music::{
    self, AlbumImportFacts, NewMusicHistory, NewTrackFile, ReleaseNaming, TrackFileRow,
    TrackFileSelection,
};
use denkeeper_db::sqlx::{self, Acquire, PgPool};
use denkeeper_organizer::NamingFormat;
use denkeeper_organizer::track_file_name_builder::{
    MusicNamingConfig, NamingAudio, NamingTrackFile, TrackNameInput, build_track_file_path,
};
use denkeeper_parser::music_title_parser::ParsedAlbumInfo;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::music_profiles::music_quality_model;
use denkeeper_profiles::quality_profile::QualityProfile;
use serde_json::{Map, Value};

use crate::import::file_attributes::{after_placing, missing_folders};
use crate::import::recycle_bin::recycle_file;
use crate::import::transfer::{self, Mode};
use crate::music_import::music_import_decision::MusicImportDecision;
use crate::music_import::track_file_deletion::record_deleted;
use crate::music_search::music_decision::track_file_formats;
use crate::music_search::music_grab::{music_flag_bits, music_flag_names};
use crate::music_search::music_release_search::music_profile;

/// Lidarr's `ImportResultType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicImportResultType {
    Imported,
    /// Approved, but the import failed.
    Skipped,
    Rejected,
}

/// A decision's outcome (Lidarr's `ImportResult`).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicImportResult {
    pub decision: MusicImportDecision,
    /// The import's errors, or the decision's rejections.
    pub errors: Vec<String>,
    /// The track file recorded.
    pub track_file_id: Option<i32>,
}

impl MusicImportResult {
    #[must_use]
    pub fn result_type(&self) -> MusicImportResultType {
        if !self.decision.approved() {
            MusicImportResultType::Rejected
        } else if self.errors.is_empty() {
            MusicImportResultType::Imported
        } else {
            MusicImportResultType::Skipped
        }
    }
}

/// The download the files came from (Lidarr's `DownloadClientItem` as
/// the import reads it).
#[derive(Debug, Clone, Copy)]
pub struct ImportedDownload<'a> {
    pub download_id: &'a str,
    pub client_name: Option<&'a str>,
    /// The client's output folder.
    pub output_path: Option<&'a Path>,
}

/// How the files reach the library and what came with them.
#[derive(Debug, Clone, Copy)]
pub struct ImportOptions<'a> {
    /// Lidarr's "replace existing files": the albums' files go first.
    pub replace_existing: bool,
    pub download: Option<ImportedDownload<'a>>,
    pub mode: Mode,
    /// The files' folder name, parsed.
    pub folder: Option<&'a ParsedAlbumInfo>,
}

/// Lidarr's `Import`: the approved decisions imported (by track number,
/// the larger file first), the others returned with their rejections.
///
/// # Errors
/// The database's.
pub async fn import_approved_tracks(
    pool: &PgPool,
    decisions: Vec<MusicImportDecision>,
    options: &ImportOptions<'_>,
) -> Result<Vec<MusicImportResult>, sqlx::Error> {
    let settings = crate::media_settings::media_management(pool).await?;
    let naming = music::music_naming_config(pool).await?;
    let roots = music::music_root_folders(pool).await?;
    let profiles = music::music_quality_profiles(pool).await?;
    let definitions = music::music_quality_definitions(pool).await?;
    let formats = denkeeper_db::profiles::formats_in(pool, Library::Music).await?;
    let (approved, rejected): (Vec<_>, Vec<_>) = decisions
        .into_iter()
        .partition(MusicImportDecision::approved);

    // Each album's release becomes its monitored one, its files gone
    // first when replacing.
    let mut albums: Vec<i32> = Vec::new();
    for decision in &approved {
        let (Some(album_id), Some(release_id)) = (decision.album_id, decision.release_id) else {
            continue;
        };
        if albums.contains(&album_id) {
            continue;
        }
        albums.push(album_id);
        if options.replace_existing {
            remove_existing_files(pool, album_id, &settings).await?;
        }
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        music::set_monitored_release(&mut transaction, release_id).await?;
        transaction.commit().await?;
    }

    let mut loaded = Loaded::default();
    let mut ordered: Vec<(i32, Reverse<i64>, usize)> = Vec::new();
    for (index, decision) in approved.iter().enumerate() {
        let first_track = match decision.release_id {
            Some(release) => loaded
                .naming(pool, release)
                .await?
                .map(|naming| {
                    naming
                        .tracks
                        .iter()
                        .filter(|(id, _)| decision.track_ids.contains(id))
                        .map(|(_, track)| track.absolute_track_number)
                        .min()
                        .unwrap_or(0)
                })
                .unwrap_or(0),
            None => 0,
        };
        ordered.push((first_track, Reverse(decision.file.size), index));
    }
    // Lidarr orders each artist's by quality first; the track number and
    // size order over them is stable.
    let mut by_quality: Vec<usize> = (0..approved.len()).collect();
    let mut artist_profiles: HashMap<i32, QualityProfile> = HashMap::new();
    for decision in &approved {
        if let Some(artist) = decision.artist_id
            && !artist_profiles.contains_key(&artist)
            && let Some(row) = music::artist_judge_row(pool, artist).await?
            && let Some(profile) = profiles
                .iter()
                .find(|profile| profile.id == row.quality_profile_id)
        {
            artist_profiles.insert(artist, music_profile(profile, &definitions));
        }
    }
    by_quality.sort_by(|left, right| {
        let (left, right) = (&approved[*left], &approved[*right]);
        let quality = match left.artist_id.and_then(|id| artist_profiles.get(&id)) {
            Some(profile) if left.artist_id == right.artist_id => profile.compare_models(
                &music_quality_model(&right.file.quality),
                &music_quality_model(&left.file.quality),
            ),
            _ => Ordering::Equal,
        };
        quality.then(right.file.size.cmp(&left.file.size))
    });
    let rank: HashMap<usize, usize> = by_quality
        .iter()
        .enumerate()
        .map(|(rank, index)| (*index, rank))
        .collect();
    ordered.sort_by_key(|(track, size, index)| (*track, *size, rank[index]));

    let mut imported_tracks: Vec<i32> = Vec::new();
    let mut slots: Vec<Option<MusicImportResult>> = vec![None; approved.len()];
    for (_, _, index) in ordered {
        let decision = &approved[index];
        let outcome = if decision
            .track_ids
            .iter()
            .any(|track| imported_tracks.contains(track))
        {
            Err("Track has already been imported".to_owned())
        } else {
            let context = Context {
                settings: &settings,
                naming: &naming,
                roots: &roots,
                formats: &formats,
                definitions: &definitions,
                profile: decision.artist_id.and_then(|id| artist_profiles.get(&id)),
                options,
            };
            import_one(pool, &mut loaded, &context, decision).await?
        };
        if outcome.is_ok() {
            imported_tracks.extend(&decision.track_ids);
        }
        slots[index] = Some(match outcome {
            Ok(file_id) => MusicImportResult {
                decision: decision.clone(),
                errors: Vec::new(),
                track_file_id: Some(file_id),
            },
            Err(error) => MusicImportResult {
                decision: decision.clone(),
                errors: vec![error],
                track_file_id: None,
            },
        });
    }
    let mut results: Vec<MusicImportResult> = slots.into_iter().flatten().collect();
    results.extend(rejected.into_iter().map(|decision| MusicImportResult {
        errors: decision.rejections.clone(),
        decision,
        track_file_id: None,
    }));
    Ok(results)
}

/// What every file's import reads.
struct Context<'a> {
    settings: &'a MediaManagementSettingsResource,
    naming: &'a MusicNamingConfig,
    roots: &'a [music::MusicRootFolder],
    formats: &'a [CustomFormat],
    definitions: &'a [music::MusicQualityDefinitionRow],
    profile: Option<&'a QualityProfile>,
    options: &'a ImportOptions<'a>,
}

/// Releases' naming inputs, loaded once each.
#[derive(Default)]
struct Loaded {
    naming: HashMap<i32, Option<ReleaseNaming>>,
}

impl Loaded {
    async fn naming(
        &mut self,
        pool: &PgPool,
        release_id: i32,
    ) -> Result<Option<&ReleaseNaming>, sqlx::Error> {
        let naming = match self.naming.entry(release_id) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(music::release_naming(pool, release_id).await?)
            }
        };
        Ok(naming.as_ref())
    }
}

/// One file's import; `Err` with Lidarr's message when it failed.
async fn import_one(
    pool: &PgPool,
    loaded: &mut Loaded,
    context: &Context<'_>,
    decision: &MusicImportDecision,
) -> Result<Result<i32, String>, sqlx::Error> {
    const FAILED: &str = "Failed to import track";
    const ROOT_MISSING: &str = "Failed to import track, Root folder missing.";
    let (Some(release_id), Some(album_id)) = (decision.release_id, decision.album_id) else {
        return Ok(Err(FAILED.to_owned()));
    };
    let Some(naming) = loaded.naming(pool, release_id).await?.cloned() else {
        return Ok(Err(FAILED.to_owned()));
    };
    let Some(facts) = music::album_import_facts(pool, album_id).await? else {
        return Ok(Err(FAILED.to_owned()));
    };
    let file = &decision.file;
    let source = PathBuf::from(&file.path);
    let indexer_flags = match context.options.download {
        Some(download) => grab_flags(pool, download.download_id).await?,
        None => 0,
    };
    let mut record = NewTrackFile {
        album_id: Some(album_id),
        path: file.path.clone(),
        size: file.size,
        modified: file.modified,
        original_file_path: None,
        scene_name: None,
        release_group: file.release_group.clone(),
        quality_id: file.quality.quality.id,
        revision_version: i16::try_from(file.quality.revision.version).unwrap_or(1),
        revision_real: i16::try_from(file.quality.revision.real).unwrap_or(0),
        revision_is_repack: file.quality.revision.is_repack,
        indexer_flags,
        media_info: file.media_info.to_json(),
        track_ids: decision.track_ids.clone(),
    };
    if file.existing {
        // A file already where it is: a record of the same path is
        // replaced, without history (Lidarr's `ManualOverride`).
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        let previous = music::track_file_at(&mut transaction, &file.path).await?;
        music::delete_track_files(&mut transaction, &Vec::from_iter(previous)).await?;
        let id = record.insert(&mut transaction).await?;
        transaction.commit().await?;
        return Ok(Ok(id));
    }

    // The files holding these tracks are replaced (Lidarr's
    // `UpgradeTrackFile`).
    let old_ids: Vec<i32> = facts
        .tracks
        .iter()
        .filter(|(track, _, _)| decision.track_ids.contains(track))
        .filter_map(|(_, _, file)| *file)
        .fold(Vec::new(), |mut ids, id| {
            if !ids.contains(&id) {
                ids.push(id);
            }
            ids
        });
    let old_files = if old_ids.is_empty() {
        Vec::new()
    } else {
        music::track_files(pool, &TrackFileSelection::Ids(old_ids)).await?
    };
    let artist_path = PathBuf::from(&naming.artist_path);
    let parent = artist_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let best_root = context
        .roots
        .iter()
        .filter(|root| artist_path.starts_with(&root.path))
        .max_by_key(|root| root.path.len())
        .map(|root| PathBuf::from(&root.path));
    let (parent_exists, root_exists) = {
        let (parent, root) = (parent.clone(), best_root.clone());
        tokio::task::spawn_blocking(move || {
            (parent.is_dir(), root.is_some_and(|root| root.is_dir()))
        })
        .await
        .unwrap_or((false, false))
    };
    if (!old_files.is_empty() && !parent_exists) || !root_exists {
        return Ok(Err(ROOT_MISSING.to_owned()));
    }

    let Some(destination) = destination(context, &naming, decision, &record) else {
        return Ok(Err(FAILED.to_owned()));
    };
    if destination == source {
        return Ok(Err(FAILED.to_owned()));
    }
    let placed = {
        let (source, destination, artist_path) =
            (source.clone(), destination.clone(), artist_path.clone());
        let mode = context.options.mode;
        tokio::task::spawn_blocking(move || {
            let made = missing_folders(&artist_path, &destination);
            transfer::place(&source, &destination, mode).map(|temporary| (temporary, made))
        })
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
    };
    let (temporary, made_folders) = match placed {
        Ok(placed) => placed,
        Err(error) => {
            tracing::warn!(path = %source.display(), %error, "couldn't import track");
            return Ok(Err(
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    "Failed to import track, Permissions error".to_owned()
                } else {
                    FAILED.to_owned()
                },
            ));
        }
    };
    record.path = destination.to_string_lossy().into_owned();
    record.scene_name = file.scene_name.clone();
    record.original_file_path = Some(original_file_path(
        context
            .options
            .download
            .and_then(|download| download.output_path),
        context
            .options
            .folder
            .map(|info| info.release_title.as_str()),
        &file.path,
    ));
    let recorded = record_import(pool, context, decision, &record, &old_files).await;
    let file_id = match recorded {
        Ok(id) => id,
        Err(error) => {
            transfer::abandon(&temporary);
            return Err(error);
        }
    };
    let bin = context.settings.recycle_bin.clone();
    let old_paths: Vec<PathBuf> = old_files
        .iter()
        .map(|old| PathBuf::from(&old.path))
        .filter(|old| *old != destination)
        .collect();
    let mode = context.options.mode;
    let finished = {
        let destination = destination.clone();
        tokio::task::spawn_blocking(move || {
            transfer::finish(&temporary, &destination, &source, mode).map_err(|error| {
                format!("{} -> {}: {error}", temporary.display(), destination.display())
            })?;
            // Replaced files go to the recycle bin when there is one,
            // under their folder relative to the root.
            for old in old_paths.into_iter().filter(|old| old.is_file()) {
                let folder = old.parent().unwrap_or(Path::new(""));
                let subfolder = folder
                    .strip_prefix(&parent)
                    .unwrap_or(folder)
                    .to_string_lossy()
                    .into_owned();
                if let Err(error) = recycle_file(&bin, &old, &subfolder) {
                    tracing::warn!(path = %old.display(), %error, "replaced track file not deleted");
                }
            }
            Ok::<(), String>(())
        })
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
    };
    if let Err(error) = finished {
        tracing::error!(%error, "imported track file recorded but not in place");
    } else {
        // Lidarr's file date is the album's release date.
        let release_date = naming
            .release_date
            .map(|date| date.and_time(NaiveTime::MIN).and_utc());
        let settings = context.settings.clone();
        let _ = tokio::task::spawn_blocking(move || {
            after_placing(&settings, &destination, release_date, &made_folders);
        })
        .await;
    }
    Ok(Ok(file_id))
}

/// The file's place by the naming settings (Lidarr's `BuildTrackFilePath`
/// with the file's extension); `None` when the formats are empty.
fn destination(
    context: &Context<'_>,
    naming: &ReleaseNaming,
    decision: &MusicImportDecision,
    record: &NewTrackFile,
) -> Option<PathBuf> {
    let tracks: Vec<_> = naming
        .tracks
        .iter()
        .filter(|(id, _)| decision.track_ids.contains(id))
        .map(|(_, track)| track.clone())
        .collect();
    let file = &decision.file;
    let quality_title = context
        .definitions
        .iter()
        .find(|definition| definition.quality == record.quality_id)
        .map_or_else(
            || file.quality.quality.name.to_owned(),
            |definition| definition.title.clone(),
        );
    let media = &file.media_info;
    let audio = (*media != Default::default()).then(|| NamingAudio {
        format: media.audio_format.clone().unwrap_or_default(),
        bitrate: media.audio_bitrate,
        channels: media.audio_channels,
        bits: media.audio_bits,
        sample_rate: media.audio_sample_rate,
    });
    let naming_file = NamingTrackFile {
        path: file.path.clone(),
        scene_name: file.scene_name.clone(),
        release_group: file.release_group.clone(),
        quality_title,
        revision_version: file.quality.revision.version,
        revision_is_repack: file.quality.revision.is_repack,
        audio,
    };
    let names: Vec<NamingFormat> = match context.profile {
        Some(profile) => {
            let row = as_row(record, file.scene_name.clone());
            let (matched, _) = track_file_formats(profile, context.formats, &row);
            matched
                .iter()
                .filter_map(|(id, _)| context.formats.iter().find(|format| format.id == *id))
                .map(|format| NamingFormat {
                    name: format.name.clone(),
                    include_when_renaming: format.include_when_renaming,
                })
                .collect()
        }
        None => Vec::new(),
    };
    let extension = Path::new(&file.path)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    let input = TrackNameInput {
        config: context.naming,
        artist: &naming.artist,
        album: &naming.album,
        media: &naming.media,
        tracks: &tracks,
        file: &naming_file,
        formats: &names,
    };
    build_track_file_path(&input, &naming.artist_path, &extension)
        .ok()
        .map(PathBuf::from)
}

/// The record as a stored row, for the formats it matches.
fn as_row(record: &NewTrackFile, scene_name: Option<String>) -> TrackFileRow {
    TrackFileRow {
        id: 0,
        artist_id: None,
        album_id: record.album_id,
        path: record.path.clone(),
        size: record.size,
        modified: record.modified,
        date_added: Utc::now(),
        original_file_path: None,
        scene_name,
        release_group: record.release_group.clone(),
        quality_id: record.quality_id,
        revision_version: record.revision_version,
        revision_real: record.revision_real,
        revision_is_repack: record.revision_is_repack,
        indexer_flags: record.indexer_flags,
        media_info: record.media_info.clone(),
        track_ids: record.track_ids.clone(),
    }
}

/// In one transaction: the replaced files' records go with Lidarr's
/// `trackFileDeleted` history (reason `Upgrade`), the new one is recorded
/// with its `trackFileImported` history per track.
async fn record_import(
    pool: &PgPool,
    context: &Context<'_>,
    decision: &MusicImportDecision,
    record: &NewTrackFile,
    old_files: &[TrackFileRow],
) -> Result<i32, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    for old in old_files {
        record_deleted(&mut transaction, old, "Upgrade").await?;
    }
    let file_id = record.insert(&mut transaction).await?;
    if let Some(artist_id) = decision.artist_id {
        let file = &decision.file;
        let mut data = Map::new();
        data.insert("fileId".to_owned(), Value::from(file_id.to_string()));
        data.insert("droppedPath".to_owned(), Value::from(file.path.as_str()));
        data.insert("importedPath".to_owned(), Value::from(record.path.as_str()));
        if let Some(client) = context
            .options
            .download
            .and_then(|download| download.client_name)
        {
            data.insert("downloadClient".to_owned(), Value::from(client));
        }
        if let Some(group) = &file.release_group {
            data.insert("releaseGroup".to_owned(), Value::from(group.as_str()));
        }
        data.insert("size".to_owned(), Value::from(file.size.to_string()));
        data.insert(
            "indexerFlags".to_owned(),
            Value::from(music_flag_names(record.indexer_flags)),
        );
        let data = Value::Object(data);
        let source_title = file.scene_name.clone().unwrap_or_else(|| {
            Path::new(&file.path)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        for track_id in &decision.track_ids {
            NewMusicHistory {
                artist_id,
                album_id: decision.album_id,
                track_id: Some(*track_id),
                event_type: "trackFileImported",
                quality_id: record.quality_id,
                revision_version: record.revision_version,
                revision_real: record.revision_real,
                revision_is_repack: record.revision_is_repack,
                source_title: source_title.clone(),
                download_id: context
                    .options
                    .download
                    .map(|download| download.download_id.to_owned()),
                data: data.clone(),
            }
            .insert(&mut transaction)
            .await?;
        }
    }
    transaction.commit().await?;
    Ok(file_id)
}

/// The indexer flags the download's latest grab recorded.
async fn grab_flags(pool: &PgPool, download_id: &str) -> Result<i32, sqlx::Error> {
    if download_id.trim().is_empty() {
        return Ok(0);
    }
    let grabs = music::music_grabs_of_download(pool, download_id).await?;
    Ok(grabs
        .first()
        .and_then(|grab| grab.data.get("indexerFlags"))
        .and_then(Value::as_str)
        .map_or(0, music_flag_bits))
}

/// Lidarr's `RemoveExistingTrackFiles`: the album's files recycled, their
/// records gone with `trackFileDeleted` history (reason `Upgrade`).
async fn remove_existing_files(
    pool: &PgPool,
    album_id: i32,
    settings: &MediaManagementSettingsResource,
) -> Result<(), sqlx::Error> {
    let Some(facts): Option<AlbumImportFacts> = music::album_import_facts(pool, album_id).await?
    else {
        return Ok(());
    };
    let files = music::track_files(pool, &TrackFileSelection::Albums(vec![album_id])).await?;
    let root = Path::new(&facts.artist_path)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    for file in files {
        let path = PathBuf::from(&file.path);
        let bin = settings.recycle_bin.clone();
        let root = root.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if path.is_file() {
                let folder = path.parent().unwrap_or(Path::new(""));
                let subfolder = folder
                    .strip_prefix(&root)
                    .unwrap_or(folder)
                    .to_string_lossy()
                    .into_owned();
                if let Err(error) = recycle_file(&bin, &path, &subfolder) {
                    tracing::warn!(path = %path.display(), %error, "existing track file not deleted");
                }
            }
        })
        .await;
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        record_deleted(&mut transaction, &file, "Upgrade").await?;
        transaction.commit().await?;
    }
    Ok(())
}

/// Lidarr's `GetOriginalFilePath`: the file relative to the client's
/// output folder, else to the folder its release title names, else to
/// its grandparent folder.
fn original_file_path(output: Option<&Path>, folder_title: Option<&str>, path: &str) -> String {
    let file = Path::new(path);
    let relative = |base: &Path| {
        file.strip_prefix(base)
            .ok()
            .map(|relative| relative.to_string_lossy().into_owned())
    };
    if let Some(output) = output.and_then(Path::parent)
        && let Some(relative) = relative(output)
    {
        return relative;
    }
    if let Some(title) = folder_title
        && let Some(ancestor) = file
            .ancestors()
            .skip(1)
            .find(|ancestor| ancestor.file_name().is_some_and(|name| name == title))
        && let Some(relative) = ancestor.parent().and_then(relative)
    {
        return relative;
    }
    if let Some(grandparent) = file.parent().and_then(Path::parent)
        && let Some(relative) = relative(grandparent)
    {
        return relative;
    }
    file.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_paths_are_relative_as_lidarrs() {
        let path = "/downloads/music/Artist - Album/CD1/01 - Song.flac";
        assert_eq!(
            original_file_path(
                Some(Path::new("/downloads/music/Artist - Album")),
                None,
                path
            ),
            "Artist - Album/CD1/01 - Song.flac",
            "under the output folder's parent"
        );
        assert_eq!(
            original_file_path(None, Some("Artist - Album"), path),
            "Artist - Album/CD1/01 - Song.flac"
        );
        assert_eq!(original_file_path(None, None, path), "CD1/01 - Song.flac");
        assert_eq!(original_file_path(None, None, "/Song.flac"), "Song.flac");
    }
}
