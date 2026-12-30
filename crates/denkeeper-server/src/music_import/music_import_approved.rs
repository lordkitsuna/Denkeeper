//! Lidarr's `ImportApprovedTracks` with its `UpgradeMediaFileService`
//! and `TrackFileMovingService` (D177): approved files put in the
//! library under their names, the files they replace recycled once
//! they are in, the track files recorded with their history. Files are
//! placed under a temporary name, recorded, then named (D28).

use std::cmp::{Ordering, Reverse};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{NaiveTime, Utc};
use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::music::{
    self, AlbumImportFacts, MusicExtraFile, MusicHistoryEvent, NewMusicHistory, NewTrackFile,
    ReleaseNaming, TrackFileRow, TrackFileSelection,
};
use denkeeper_db::sqlx::{self, Acquire, PgPool};
use denkeeper_notifications::{Event, NoticeDownload};
use denkeeper_organizer::track_file_name_builder::{MusicNamingConfig, NamingTrack};
use denkeeper_parser::music_title_parser::ParsedAlbumInfo;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::music_profiles::music_quality_model;
use denkeeper_profiles::quality_profile::QualityProfile;
use serde_json::{Map, Value};

use crate::folders::Folders;
use crate::import::file_attributes::after_placing;
use crate::import::recycle_bin::recycle_file;
use crate::import::script_import::{self, ScriptDecision};
use crate::import::transfer::{self, Mode, Staged};
use crate::music_import::audio_tag::{MediaInfo, read_audio_tag};
use crate::music_import::music_extras::{
    TrackExtrasSource, import_track_extras, recycle_extras_of_deleted, recycle_music_extras,
};
use crate::music_import::music_import_decision::{MusicImportDecision, MusicImportFile};
use crate::music_import::track_file_deletion::record_deleted;
use crate::music_import::track_naming::{TrackNaming, track_file_path};
use crate::music_search::music_decision::track_file_formats;
use crate::music_search::music_grab::{music_flag_bits, music_flag_names};
use crate::music_search::music_release_search::music_profile;
use crate::notifications::notice_builder;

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
    /// The client's implementation (`Transmission`).
    pub client_type: Option<&'a str>,
    /// The client's output folder.
    pub output_path: Option<&'a Path>,
}

/// How the files reach the library and what came with them.
#[derive(Debug, Clone, Copy)]
pub struct ImportOptions<'a> {
    /// Lidarr's "replace existing files": the albums' files are replaced
    /// by the imported ones, once those are in.
    pub replace_existing: bool,
    pub download: Option<ImportedDownload<'a>>,
    pub mode: Mode,
    /// The files' folder name, parsed.
    pub folder: Option<&'a ParsedAlbumInfo>,
    /// The tracks this import cut from cue sheet images (D191), by their
    /// exact paths; empty when none were. Only these are Denkeeper's own
    /// (D192): a folder of the staging folders' name a download brings
    /// is imported by the mode like any other.
    pub cut_tracks: &'a [PathBuf],
    /// Renamed by the naming settings' formats even when renaming is off:
    /// Library Import puts each album in its own folder (D198).
    pub always_rename: bool,
    /// The covers the tags embed and the metadata files copy.
    pub folders: &'a Folders,
}

/// The import's mode for `source`; a track cut from a cue sheet image
/// is Denkeeper's own, so moved whatever the mode (D191).
fn transfer_mode(options: &ImportOptions<'_>, source: &Path) -> Mode {
    if options.cut_tracks.iter().any(|cut| cut == source) {
        Mode::Move
    } else {
        options.mode
    }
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
    let settings = crate::media_settings::music_placing(pool).await?;
    let mut naming = music::music_naming_config(pool).await?;
    naming.rename_tracks |= options.always_rename;
    let roots = music::music_root_folders(pool).await?;
    let profiles = music::music_quality_profiles(pool).await?;
    let definitions = music::music_quality_definitions(pool).await?;
    let formats = denkeeper_db::profiles::formats_in(pool, Library::Music).await?;
    let (approved, rejected): (Vec<_>, Vec<_>) = decisions
        .into_iter()
        .partition(MusicImportDecision::approved);

    // Each album's release becomes its monitored one. When replacing, its
    // files are noted, to go once the new ones are in.
    let mut albums: Vec<i32> = Vec::new();
    let mut previous: Vec<(i32, Vec<i32>)> = Vec::new();
    for decision in &approved {
        let (Some(album_id), Some(release_id)) = (decision.album_id, decision.release_id) else {
            continue;
        };
        if albums.contains(&album_id) {
            continue;
        }
        albums.push(album_id);
        // Dry run (D178): nothing replaced or chosen before the planned
        // imports.
        if crate::dry_run::active() {
            continue;
        }
        if options.replace_existing {
            let files =
                music::track_files(pool, &TrackFileSelection::Albums(vec![album_id])).await?;
            previous.push((album_id, files.iter().map(|file| file.id).collect()));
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
    // size order over them is stable. By artist first, so the order is
    // total across artists (a scan passes several), as `sort_by` needs.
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
        left.artist_id
            .cmp(&right.artist_id)
            .then(quality)
            .then(right.file.size.cmp(&left.file.size))
    });
    let rank: HashMap<usize, usize> = by_quality
        .iter()
        .enumerate()
        .map(|(rank, index)| (*index, rank))
        .collect();
    ordered.sort_by_key(|(track, size, index)| (*track, *size, rank[index]));

    // The files this import was given, never replaced as a file of the
    // album in the way of one of them.
    let sources: Vec<&str> = approved
        .iter()
        .chain(&rejected)
        .map(|decision| decision.file.path.as_str())
        .collect();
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
                sources: &sources,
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
    if options.replace_existing {
        // The albums' earlier files go once the new ones are in.
        for (album_id, files) in &previous {
            let replaced = Replaced {
                album_id: *album_id,
                previous: files,
                results: &results,
                imported_tracks: &imported_tracks,
                rejected: &rejected,
            };
            remove_replaced_files(pool, &replaced, &settings).await?;
        }
        // Lidarr's `AlbumImportedEvent` per album with an import; its
        // notification only for a "new download", which Lidarr passes as
        // "replace existing". It names no replaced files: Lidarr's
        // `RemoveExistingTrackFiles` ran before the imports.
        loaded.replaced.clear();
        album_import_notices(pool, &results, options, &mut loaded.replaced).await?;
    }
    results.extend(rejected.into_iter().map(|decision| MusicImportResult {
        errors: decision.rejections.clone(),
        decision,
        track_file_id: None,
    }));
    Ok(results)
}

/// The `ReleaseImport` notice of each album the results imported into,
/// with its new and replaced files.
async fn album_import_notices(
    pool: &PgPool,
    results: &[MusicImportResult],
    options: &ImportOptions<'_>,
    replaced: &mut HashMap<i32, Vec<TrackFileRow>>,
) -> Result<(), sqlx::Error> {
    let mut albums: Vec<(i32, i32)> = Vec::new();
    for result in results {
        if let (Some(_), Some(album), Some(artist)) = (
            result.track_file_id,
            result.decision.album_id,
            result.decision.artist_id,
        ) && !albums.contains(&(album, artist))
        {
            albums.push((album, artist));
        }
    }
    for (album_id, artist_id) in albums {
        let ids: Vec<i32> = results
            .iter()
            .filter(|result| result.decision.album_id == Some(album_id))
            .filter_map(|result| result.track_file_id)
            .collect();
        let files = music::track_files(pool, &TrackFileSelection::Ids(ids)).await?;
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        let mut notice = notice_builder::artist_notice(
            &mut transaction,
            Event::ReleaseImport,
            artist_id,
            &[album_id],
        )
        .await?;
        if notice.albums.is_empty() {
            continue;
        }
        notice_builder::add_track_files(&mut transaction, &mut notice, &files).await?;
        notice.replaced_files = replaced
            .remove(&album_id)
            .unwrap_or_default()
            .iter()
            .map(notice_builder::track_notice_file)
            .collect();
        notice.download = options.download.map(|download| NoticeDownload {
            client: download.client_name.map(str::to_owned),
            client_type: download.client_type.map(str::to_owned),
            download_id: Some(download.download_id.to_owned()),
        });
        notice_builder::queue(&mut transaction, &notice).await?;
        transaction.commit().await?;
    }
    Ok(())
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
    /// The paths of all the files the import was given.
    sources: &'a [&'a str],
}

/// Releases' naming inputs, loaded once each.
#[derive(Default)]
struct Loaded {
    naming: HashMap<i32, Option<ReleaseNaming>>,
    /// The files imports replaced, by album (Lidarr's `allOldTrackFiles`).
    replaced: HashMap<i32, Vec<TrackFileRow>>,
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
        // The file stays where it is, so its extras stay with it (Lidarr
        // recycles them with the old record).
        let extras = match previous {
            Some(previous) => music::detach_music_extra_files(&mut transaction, previous).await?,
            None => Vec::new(),
        };
        music::delete_track_files(&mut transaction, &Vec::from_iter(previous)).await?;
        let id = record.insert(&mut transaction).await?;
        music::attach_music_extra_files(&mut transaction, &extras, id).await?;
        transaction.commit().await?;
        write_tags_after_import(pool, context.options.folders, id, false).await;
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
    let mut old_files = if old_ids.is_empty() {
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
    // A file already at its name (an album organized before a library
    // reset, D217): recorded where it is, nothing moved.
    let in_place = destination == source || {
        let (source, destination) = (source.clone(), destination.clone());
        tokio::task::spawn_blocking(move || same_entry_spelled_otherwise(&source, &destination))
            .await
            .unwrap_or(false)
    };
    if in_place {
        if crate::dry_run::active() {
            return Ok(Err(crate::dry_run::plan_import(
                pool,
                Library::Music,
                &naming.artist.name,
                &source,
                &destination,
            )
            .await));
        }
        note_origin(&mut record, context, file);
        let in_place = InPlace {
            album_id,
            destination: &destination,
            root: &parent,
            old_files,
        };
        return import_in_place(pool, loaded, context, decision, &record, in_place).await;
    }
    // Replacing the album's files: one of them at the name is replaced by
    // this file whatever tracks it holds, set aside until the record
    // commits (D181), as Lidarr's removal before the imports frees the
    // name; never one the import was given too.
    if context.options.replace_existing
        && !old_files
            .iter()
            .any(|old| Path::new(&old.path) == destination)
    {
        let album_files =
            music::track_files(pool, &TrackFileSelection::Albums(vec![album_id])).await?;
        old_files.extend(album_files.into_iter().filter(|old| {
            Path::new(&old.path) == destination && !context.sources.contains(&old.path.as_str())
        }));
    }
    // Lidarr's `DestinationAlreadyExistsException`: only a file this
    // import replaces may be at the name. Anything else there (a file not
    // scanned yet, an unmapped track file) would be overwritten.
    let replaced_here = old_files
        .iter()
        .any(|old| Path::new(&old.path) == destination);
    let taken = {
        let destination = destination.clone();
        tokio::task::spawn_blocking(move || std::fs::symlink_metadata(destination).is_ok())
            .await
            .unwrap_or(true)
    };
    if taken && !replaced_here {
        return Ok(Err(format!(
            "A file already exists at {}",
            destination.display()
        )));
    }
    if crate::dry_run::active() {
        return Ok(Err(crate::dry_run::plan_import(
            pool,
            Library::Music,
            &naming.artist.name,
            &source,
            &destination,
        )
        .await));
    }
    note_origin(&mut record, context, file);
    // Lidarr's script import (D96): the script may place the file
    // itself, and says so by its exit code.
    if let Some(script) = script_import::configured(context.settings) {
        let mode = transfer_mode(context.options, &source);
        // Lidarr's `TrackFolderCreatedEvent`: the folders that weren't
        // there before the script.
        let missing_folders: Vec<PathBuf> = {
            let mut folders = vec![artist_path.clone()];
            folders.extend(destination.parent().map(Path::to_path_buf));
            folders.dedup();
            tokio::task::spawn_blocking(move || {
                folders.retain(|folder| !folder.is_dir());
                folders
            })
            .await
            .unwrap_or_default()
        };
        let environment = script_environment(
            pool,
            context,
            &naming,
            decision,
            &record,
            &destination,
            mode,
        )
        .await?;
        let ran = script_import::run_by_exit_code_in_background(
            script,
            source.clone(),
            destination.clone(),
            environment,
        )
        .await;
        match ran {
            Ok(ScriptDecision::DeferMove) => {}
            Ok(decided) => {
                let scripted = ScriptedTrack {
                    decision: decided,
                    naming: &naming,
                    album_id,
                    artist_path: &artist_path,
                    source: &source,
                    destination: &destination,
                    mode,
                    old_files: &old_files,
                    missing_folders,
                };
                return import_scripted(pool, loaded, context, decision, record, scripted).await;
            }
            Err(error) => return Ok(Err(error)),
        }
    }
    let reflinks = crate::media_settings::use_reflinks(pool).await?;
    let placed = Staged::stage(
        &artist_path,
        &source,
        &destination,
        transfer_mode(context.options, &source),
        reflinks,
    )
    .await;
    let staged = match placed {
        Ok(staged) => staged,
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
    let mode = transfer_mode(context.options, &source);
    let placement = if mode == Mode::Move {
        Placement::Moved
    } else {
        Placement::Kept
    };
    let (file_id, old_extras, transaction) = staged
        .recorded(record_import(
            pool, context, decision, &record, &old_files, placement,
        ))
        .await?;
    let bin = context.settings.recycle_bin.clone();
    let (same_name, old_paths): (Vec<PathBuf>, Vec<PathBuf>) = old_files
        .iter()
        .map(|old| PathBuf::from(&old.path))
        .partition(|old| *old == destination);
    // The file takes its name before the record is committed, so an
    // import is never recorded without its file in place. One of the same
    // name is set aside first, so it isn't overwritten, and recycled after
    // the commit (D181).
    let named = staged
        .name_and_commit(
            !same_name.is_empty(),
            transaction,
            "imported track file in place but not recorded",
        )
        .await?;
    let aside = match named {
        Ok(aside) => aside,
        Err(error) => {
            tracing::warn!(path = %destination.display(), %error, "couldn't name imported track");
            return Ok(Err(
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    "Failed to import track, Permissions error".to_owned()
                } else {
                    FAILED.to_owned()
                },
            ));
        }
    };
    let made_folders = staged.made_folders;
    loaded
        .replaced
        .entry(album_id)
        .or_default()
        .extend(old_files.iter().cloned());
    let finished = {
        let (destination, source) = (destination.clone(), source.clone());
        tokio::task::spawn_blocking(move || {
            transfer::remove_moved_source(&source, &destination, mode);
            if let Some(aside) = aside {
                let folder = destination.parent().unwrap_or(Path::new(""));
                aside.recycle(&bin, &recycle_subfolder(folder, &parent));
            }
            // Replaced files go to the recycle bin when there is one,
            // under their folder relative to the root, with their extras.
            recycle_music_extras(&bin, &old_extras);
            for old in old_paths.iter().filter(|old| old.is_file()) {
                let folder = old.parent().unwrap_or(Path::new(""));
                let subfolder = recycle_subfolder(folder, &parent);
                if let Err(error) = recycle_file(&bin, old, &subfolder) {
                    tracing::warn!(path = %old.display(), %error, "replaced track file not deleted");
                }
            }
        })
        .await
    };
    if finished.is_ok() {
        let recorded = Recorded {
            file_id,
            naming: &naming,
            artist_path: &artist_path,
            album_id: record.album_id,
            path: destination,
            source,
            mode,
            made_folders,
        };
        after_recorded(pool, context, decision, recorded).await;
    }
    Ok(Ok(file_id))
}

/// A track file placed and recorded, for [`after_recorded`].
struct Recorded<'a> {
    file_id: i32,
    naming: &'a ReleaseNaming,
    artist_path: &'a Path,
    album_id: Option<i32>,
    /// Where the file is now.
    path: PathBuf,
    /// Where it came from.
    source: PathBuf,
    mode: Mode,
    /// The folders the import made.
    made_folders: Vec<PathBuf>,
}

/// What follows a placed and recorded track file: its date (the album's
/// release date, as Lidarr's) and permissions (D93), its tags, its extras
/// and the metadata files. Failures are logged; the import stands.
async fn after_recorded(
    pool: &PgPool,
    context: &Context<'_>,
    decision: &MusicImportDecision,
    recorded: Recorded<'_>,
) {
    let Recorded {
        file_id,
        naming,
        artist_path,
        album_id,
        path,
        source,
        mode,
        made_folders,
    } = recorded;
    let release_date = naming
        .release_date
        .map(|date| date.and_time(NaiveTime::MIN).and_utc());
    let made_artist_folder = made_folders.iter().any(|made| made == artist_path);
    let made_album_folder = path.parent().is_some_and(|folder| {
        folder != artist_path && made_folders.iter().any(|made| made == folder)
    });
    let settings = context.settings.clone();
    let placed = path.clone();
    crate::blocking::run("set placed file attributes", move || {
        after_placing(&settings, &placed, release_date, &made_folders);
    })
    .await;
    // Lidarr's `UpgradeTrackFile` tags a new download once moved.
    write_tags_after_import(pool, context.options.folders, file_id, true).await;
    let Some(artist_id) = decision.artist_id else {
        return;
    };
    let extras = TrackExtrasSource {
        artist_id,
        artist_path: artist_path.to_path_buf(),
        album_id,
        track_file_id: file_id,
        track_file_path: path,
        source,
        read_only: mode != Mode::Move,
    };
    if let Err(error) = import_track_extras(pool, context.settings, extras).await {
        tracing::warn!(%error, "extra files of an imported track not recorded");
    }
    if let Err(error) = crate::metadata_files::music_writer::write_imported_track(
        pool,
        context.options.folders,
        artist_id,
        file_id,
        made_artist_folder,
        made_album_folder,
    )
    .await
    {
        tracing::warn!(%error, "metadata files of an imported track not written");
    }
}

/// What the import script did with a track file, for
/// [`import_scripted`].
struct ScriptedTrack<'a> {
    /// `MoveComplete` or `RenameRequested`.
    decision: ScriptDecision,
    naming: &'a ReleaseNaming,
    album_id: i32,
    artist_path: &'a Path,
    source: &'a Path,
    /// Where the script was told to put the file.
    destination: &'a Path,
    mode: Mode,
    /// The files the import replaces.
    old_files: &'a [TrackFileRow],
    /// The artist's and album's folders that weren't there before the
    /// script ran.
    missing_folders: Vec<PathBuf>,
}

/// Lidarr's script import once the script placed the file at its
/// destination (exit code 0), or placed it and asked for it to be named
/// again (2): its media info is read again, as the file may have
/// changed (a transcode), and it takes the name the settings then give.
/// Then it is recorded as any import and the files it replaces are
/// recycled; the source is the script's. The rename is an import's
/// (D181): placed beside the name, recorded, named, a replaced file of
/// that name set aside and recycled after the commit.
async fn import_scripted(
    pool: &PgPool,
    loaded: &mut Loaded,
    context: &Context<'_>,
    decision: &MusicImportDecision,
    mut record: NewTrackFile,
    scripted: ScriptedTrack<'_>,
) -> Result<Result<i32, String>, sqlx::Error> {
    let script_file = scripted.destination.to_path_buf();
    // The script moved the file when its source is gone.
    let placement = {
        let source = scripted.source.to_path_buf();
        let gone = tokio::task::spawn_blocking(move || std::fs::symlink_metadata(source).is_err())
            .await
            .unwrap_or(false);
        if gone {
            Placement::Moved
        } else {
            Placement::Kept
        }
    };
    let renamed = if scripted.decision == ScriptDecision::RenameRequested {
        let reading = script_file.clone();
        let tag = tokio::task::spawn_blocking(move || read_audio_tag(&reading)).await;
        if let Some(tag) = tag.ok().filter(|tag| tag.is_valid) {
            record.media_info = tag.media_info.to_json();
        }
        destination(context, scripted.naming, decision, &record)
            .filter(|renamed| *renamed != script_file)
    } else {
        None
    };
    // A script that said it placed the file but left none: nothing to
    // record.
    let exists = {
        let check = script_file.clone();
        tokio::task::spawn_blocking(move || check.is_file())
            .await
            .unwrap_or(false)
    };
    if !exists {
        return Ok(Err(format!(
            "Script didn't place the file at {}",
            script_file.display()
        )));
    }
    let placed = renamed.clone().unwrap_or_else(|| script_file.clone());
    record.path = placed.to_string_lossy().into_owned();
    let (file_id, old_extras, aside) = if let Some(renamed) = &renamed {
        let not_renamed = |error: std::io::Error| {
            format!(
                "Couldn't rename {} to {}: {error}",
                script_file.display(),
                renamed.display()
            )
        };
        // Nothing else may be at the new name (Lidarr's
        // `DestinationAlreadyExistsException`) but a file the import
        // replaces.
        let same_name = scripted
            .old_files
            .iter()
            .any(|old| Path::new(&old.path) == renamed.as_path());
        if !same_name {
            let to = renamed.clone();
            let taken = tokio::task::spawn_blocking(move || std::fs::symlink_metadata(&to).is_ok())
                .await
                .unwrap_or(true);
            if taken {
                return Ok(Err(not_renamed(std::io::Error::from(
                    std::io::ErrorKind::AlreadyExists,
                ))));
            }
        }
        let staged = match Staged::stage(
            scripted.artist_path,
            &script_file,
            renamed,
            Mode::Move,
            false,
        )
        .await
        {
            Ok(staged) => staged,
            Err(error) => return Ok(Err(not_renamed(error))),
        };
        let (file_id, old_extras, transaction) = staged
            .recorded(record_import(
                pool,
                context,
                decision,
                &record,
                scripted.old_files,
                placement,
            ))
            .await?;
        let named = staged
            .name_and_commit(
                same_name,
                transaction,
                "script's track file renamed but not recorded",
            )
            .await?;
        match named {
            Ok(aside) => (file_id, old_extras, aside),
            Err(error) => return Ok(Err(not_renamed(error))),
        }
    } else {
        let (file_id, old_extras, transaction) = record_import(
            pool,
            context,
            decision,
            &record,
            scripted.old_files,
            placement,
        )
        .await?;
        transaction.commit().await?;
        (file_id, old_extras, None)
    };
    let made_folders = {
        let mut made = scripted.missing_folders;
        tokio::task::spawn_blocking(move || {
            made.retain(|folder| folder.is_dir());
            made
        })
        .await
        .unwrap_or_default()
    };
    loaded
        .replaced
        .entry(scripted.album_id)
        .or_default()
        .extend(scripted.old_files.iter().cloned());
    // The replaced files, unless the script put the new one in their
    // place, go to the recycle bin with their extras.
    let parent = scripted
        .artist_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let old_paths: Vec<PathBuf> = scripted
        .old_files
        .iter()
        .map(|old| PathBuf::from(&old.path))
        .filter(|old| *old != placed)
        .collect();
    let bin = context.settings.recycle_bin.clone();
    let named = placed.clone();
    crate::blocking::run("recycle replaced track files", move || {
        if renamed.is_some() {
            transfer::remove_moved_source(&script_file, &named, Mode::Move);
        }
        if let Some(aside) = aside {
            let folder = named.parent().unwrap_or(Path::new(""));
            aside.recycle(&bin, &recycle_subfolder(folder, &parent));
        }
        recycle_music_extras(&bin, &old_extras);
        for old in old_paths.iter().filter(|old| old.is_file()) {
            let folder = old.parent().unwrap_or(Path::new(""));
            let subfolder = recycle_subfolder(folder, &parent);
            if let Err(error) = recycle_file(&bin, old, &subfolder) {
                tracing::warn!(path = %old.display(), %error, "replaced track file not deleted");
            }
        }
    })
    .await;
    let recorded = Recorded {
        file_id,
        naming: scripted.naming,
        artist_path: scripted.artist_path,
        album_id: record.album_id,
        path: placed,
        source: scripted.source.to_path_buf(),
        mode: scripted.mode,
        made_folders,
    };
    after_recorded(pool, context, decision, recorded).await;
    Ok(Ok(file_id))
}

/// Lidarr's `ImportScriptService.TryImport` environment (`Lidarr_*`).
/// Lidarr passes it no download, so its `Lidarr_Download_*` are always
/// empty there; they name the download here. Track numbers are the
/// absolute ones; the album's genres are empty, as MusicBrainz gives
/// albums none.
async fn script_environment(
    pool: &PgPool,
    context: &Context<'_>,
    naming: &ReleaseNaming,
    decision: &MusicImportDecision,
    record: &NewTrackFile,
    destination: &Path,
    mode: Mode,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    let file = &decision.file;
    let mut connection = pool.acquire().await?;
    let notice = notice_builder::artist_notice(
        &mut connection,
        Event::Download,
        naming.artist_id,
        &[naming.album_id],
    )
    .await?;
    drop(connection);
    let tags = notice.artist.map(|artist| artist.tags).unwrap_or_default();
    let application_url = script_import::application_url(pool).await?;
    let tracks: Vec<(i32, &NamingTrack)> = decision
        .track_ids
        .iter()
        .filter_map(|id| {
            naming
                .tracks
                .iter()
                .find(|(track, _)| track == id)
                .map(|(_, track)| (*id, track))
        })
        .collect();
    let track_ids: Vec<String> = tracks.iter().map(|(id, _)| id.to_string()).collect();
    let numbers: Vec<String> = tracks
        .iter()
        .map(|(_, track)| track.absolute_track_number.to_string())
        .collect();
    let titles: Vec<&str> = tracks
        .iter()
        .map(|(_, track)| track.title.as_str())
        .collect();
    let formats: Vec<String> = match context.profile {
        Some(profile) => {
            let row = as_row(record, file.scene_name.clone());
            let (matched, _) = track_file_formats(profile, context.formats, &row);
            matched.into_iter().map(|(_, name)| name).collect()
        }
        None => Vec::new(),
    };
    let download = context.options.download;
    let mut environment = vec![
        ("Lidarr_SourcePath", file.path.clone()),
        (
            "Lidarr_DestinationPath",
            destination.to_string_lossy().into_owned(),
        ),
        (
            "Lidarr_InstanceName",
            crate::notifications::delivery::INSTANCE_NAME.to_owned(),
        ),
        ("Lidarr_ApplicationUrl", application_url),
        (
            "Lidarr_TransferMode",
            script_import::transfer_mode_name(mode).to_owned(),
        ),
        ("Lidarr_Artist_Id", naming.artist_id.to_string()),
        ("Lidarr_Artist_Name", naming.artist.name.clone()),
        ("Lidarr_Artist_Path", naming.artist_path.clone()),
        (
            "Lidarr_Artist_MBId",
            naming.artist.foreign_artist_id.clone(),
        ),
        ("Lidarr_Artist_Tags", tags.join("|")),
        ("Lidarr_Album_Id", naming.album_id.to_string()),
        ("Lidarr_Album_Title", naming.album.title.clone()),
        ("Lidarr_Album_MBId", naming.album.foreign_album_id.clone()),
        (
            "Lidarr_Album_ReleaseDate",
            naming
                .release_date
                .map(|date| date.format("%Y-%m-%d").to_string())
                .unwrap_or_default(),
        ),
        ("Lidarr_Album_Genres", naming.album.genres.join("|")),
        ("Lidarr_TrackFile_TrackCount", tracks.len().to_string()),
        ("Lidarr_TrackFile_TrackIds", track_ids.join(",")),
        ("Lidarr_TrackFile_TrackNumbers", numbers.join(",")),
        ("Lidarr_TrackFile_TrackTitles", titles.join("|")),
        (
            "Lidarr_TrackFile_Quality",
            file.quality.quality.name.to_owned(),
        ),
        (
            "Lidarr_TrackFile_QualityVersion",
            file.quality.revision.version.to_string(),
        ),
        (
            "Lidarr_TrackFile_ReleaseGroup",
            file.release_group.clone().unwrap_or_default(),
        ),
        (
            "Lidarr_TrackFile_SceneName",
            file.scene_name.clone().unwrap_or_default(),
        ),
        (
            "Lidarr_Download_Client",
            download
                .and_then(|download| download.client_name)
                .unwrap_or_default()
                .to_owned(),
        ),
        (
            "Lidarr_Download_Client_Type",
            download
                .and_then(|download| download.client_type)
                .unwrap_or_default()
                .to_owned(),
        ),
        (
            "Lidarr_Download_Id",
            download
                .map(|download| download.download_id)
                .unwrap_or_default()
                .to_owned(),
        ),
    ];
    // Lidarr's audio-only media info, when the file's was read.
    let media = &file.media_info;
    if *media != MediaInfo::default() {
        environment.extend([
            (
                "Lidarr_TrackFile_MediaInfo_AudioChannels",
                media.audio_channels.to_string(),
            ),
            (
                "Lidarr_TrackFile_MediaInfo_AudioCodec",
                media.audio_format.clone().unwrap_or_default(),
            ),
            (
                "Lidarr_TrackFile_MediaInfo_AudioBitRate",
                media.audio_bitrate.to_string(),
            ),
            (
                "Lidarr_TrackFile_MediaInfo_AudioSampleRate",
                media.audio_sample_rate.to_string(),
            ),
            (
                "Lidarr_TrackFile_MediaInfo_BitsPerSample",
                media.audio_bits.to_string(),
            ),
        ]);
    }
    environment.push(("Lidarr_TrackFile_CustomFormat", formats.join("|")));
    Ok(environment
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect())
}

/// The file's place by the naming settings (Lidarr's `BuildTrackFilePath`
/// with the file's extension); `None` when the formats are empty.
fn destination(
    context: &Context<'_>,
    naming: &ReleaseNaming,
    decision: &MusicImportDecision,
    record: &NewTrackFile,
) -> Option<PathBuf> {
    let naming_of = TrackNaming {
        config: context.naming,
        definitions: context.definitions,
        formats: context.formats,
        profile: context.profile,
    };
    track_file_path(
        naming_of,
        naming,
        &as_row(record, decision.file.scene_name.clone()),
    )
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

/// What becomes of the decision's file, for [`record_import`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement<'a> {
    /// The source goes once the import commits: a move.
    Moved,
    /// The source stays: a copy or a link.
    Kept,
    /// The file already is at its name; `paths` are its own and the
    /// naming's spelling of it, and any record at either is this file's.
    InPlace { paths: [&'a str; 2] },
}

/// In one transaction: the replaced files' records go with Lidarr's
/// `trackFileDeleted` history (reason `Upgrade`), the new one is recorded
/// with its `trackFileImported` history per track. The new record's id
/// and the replaced files' extras, to recycle; the transaction is
/// returned uncommitted, for the caller to commit once the file has its
/// name.
///
/// A record of no track at the new path is stale (nothing is on disk
/// there, or the file would have been in the way) and goes, so it can't
/// fail the import on the path's uniqueness. One at the source goes only
/// when the source does (a move, D224): a copied or linked source keeps
/// its record. A file recorded in place replaces whatever record its
/// paths had, keeping that record's extras.
async fn record_import(
    pool: &PgPool,
    context: &Context<'_>,
    decision: &MusicImportDecision,
    record: &NewTrackFile,
    old_files: &[TrackFileRow],
    placement: Placement<'_>,
) -> Result<
    (
        i32,
        Vec<MusicExtraFile>,
        sqlx::Transaction<'static, sqlx::Postgres>,
    ),
    sqlx::Error,
> {
    let mut transaction = pool.begin().await?;
    let mut old_extras = Vec::new();
    for old in old_files {
        old_extras.extend(record_deleted(&mut transaction, old, "Upgrade").await?);
    }
    let mut carried_extras: Vec<i32> = Vec::new();
    match placement {
        Placement::InPlace { paths } => {
            for path in paths {
                if let Some(previous) = music::track_file_at(&mut transaction, path).await? {
                    carried_extras
                        .extend(music::detach_music_extra_files(&mut transaction, previous).await?);
                    music::delete_track_files(&mut transaction, &[previous]).await?;
                }
            }
        }
        Placement::Moved | Placement::Kept => {
            music::delete_unmapped_track_file_at(&mut transaction, &record.path).await?;
        }
    }
    // A file a disk scan kept as of no track is recorded again here.
    if placement == Placement::Moved && record.path != decision.file.path {
        music::delete_unmapped_track_file_at(&mut transaction, &decision.file.path).await?;
    }
    let file_id = record.insert(&mut transaction).await?;
    if !carried_extras.is_empty() {
        music::attach_music_extra_files(&mut transaction, &carried_extras, file_id).await?;
    }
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
                event_type: MusicHistoryEvent::TrackFileImported,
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
    Ok((file_id, old_extras, transaction))
}

/// Notes where the file came from on its record: its scene name and its
/// path relative to the download or its folder.
fn note_origin(record: &mut NewTrackFile, context: &Context<'_>, file: &MusicImportFile) {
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
}

/// Blocking: whether `destination` is `source`'s own name spelled
/// otherwise: in the same folder, under a name differing only in letter
/// case, and the same file (a case-insensitive filesystem). Not a second
/// hard link elsewhere, which would leave the source's name behind.
fn same_entry_spelled_otherwise(source: &Path, destination: &Path) -> bool {
    let (Some(source_folder), Some(source_name), Some(folder), Some(name)) = (
        source.parent(),
        source.file_name(),
        destination.parent(),
        destination.file_name(),
    ) else {
        return false;
    };
    let lowercase = |name: &std::ffi::OsStr| name.to_string_lossy().to_lowercase();
    lowercase(source_name) == lowercase(name)
        && transfer::same_file(source_folder, folder).unwrap_or(false)
        && transfer::same_file(source, destination).unwrap_or(false)
}

/// A file already at its name, for [`import_in_place`].
struct InPlace<'a> {
    album_id: i32,
    /// The naming's path for it: the file's own, or the same file spelled
    /// otherwise.
    destination: &'a Path,
    /// The artists' root folder, for the recycle bin's subfolders.
    root: &'a Path,
    /// The album's files holding the file's tracks.
    old_files: Vec<TrackFileRow>,
}

/// A file already at its naming destination recorded where it is (any
/// record there replaced, its extras kept), with its import history and
/// the album's tags; the album's other files holding its tracks are
/// replaced as by any import. Library Import adds such files after a
/// library reset (D217).
async fn import_in_place(
    pool: &PgPool,
    loaded: &mut Loaded,
    context: &Context<'_>,
    decision: &MusicImportDecision,
    record: &NewTrackFile,
    in_place: InPlace<'_>,
) -> Result<Result<i32, String>, sqlx::Error> {
    let destination = in_place.destination.to_string_lossy().into_owned();
    // A record at the file's own path is this file's, never a replaced one.
    let others: Vec<TrackFileRow> = in_place
        .old_files
        .into_iter()
        .filter(|old| old.path != record.path && old.path != destination)
        .collect();
    let placement = Placement::InPlace {
        paths: [record.path.as_str(), destination.as_str()],
    };
    let (file_id, old_extras, transaction) =
        record_import(pool, context, decision, record, &others, placement).await?;
    transaction.commit().await?;
    loaded
        .replaced
        .entry(in_place.album_id)
        .or_default()
        .extend(others.iter().cloned());
    let bin = context.settings.recycle_bin.clone();
    let root = in_place.root.to_path_buf();
    let kept = PathBuf::from(&record.path);
    let old_paths: Vec<PathBuf> = others.iter().map(|old| PathBuf::from(&old.path)).collect();
    crate::blocking::run("recycle replaced track files", move || {
        recycle_music_extras(&bin, &old_extras);
        for old in old_paths.iter().filter(|old| old.is_file()) {
            // Never the file just recorded, under another name.
            if transfer::same_file(old, &kept).unwrap_or(true) {
                continue;
            }
            let folder = old.parent().unwrap_or(Path::new(""));
            let subfolder = recycle_subfolder(folder, &root);
            if let Err(error) = recycle_file(&bin, old, &subfolder) {
                tracing::warn!(path = %old.display(), %error, "replaced track file not deleted");
            }
        }
    })
    .await;
    write_tags_after_import(pool, context.options.folders, file_id, true).await;
    Ok(Ok(file_id))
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

/// Where in the recycle bin a file from `folder` goes: its place under
/// the artists' `root`, or, for a folder outside it, the folder's own
/// name (a whole absolute path would make the join leave the bin).
pub(crate) fn recycle_subfolder(folder: &Path, root: &Path) -> String {
    match folder.strip_prefix(root) {
        Ok(relative) => relative.to_string_lossy().into_owned(),
        Err(_) => folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// An album's import when replacing, for [`remove_replaced_files`].
struct Replaced<'a> {
    album_id: i32,
    /// The album's track files before the import.
    previous: &'a [i32],
    /// The approved files' results.
    results: &'a [MusicImportResult],
    /// The tracks the import put new files in for.
    imported_tracks: &'a [i32],
    rejected: &'a [MusicImportDecision],
}

/// Lidarr's `RemoveExistingTrackFiles`, but once the new files are in:
/// the album's earlier files still recorded go to the recycle bin, their
/// records with `trackFileDeleted` history (reason `Upgrade`), so the
/// album holds only the imported files. Each import already replaced the
/// files holding its tracks, the one at its name set aside until its
/// record committed (D181); these are the rest. None goes unless at least
/// one file of the album imported and none of its approved files failed,
/// so a failed import never leaves the album without either copy; a file
/// holding a rejected file's track, or a rejected file itself (a manual
/// import's library file), stays. A file that couldn't be recycled keeps
/// its record.
async fn remove_replaced_files(
    pool: &PgPool,
    replaced: &Replaced<'_>,
    settings: &MediaManagementSettingsResource,
) -> Result<(), sqlx::Error> {
    let of_album: Vec<&MusicImportResult> = replaced
        .results
        .iter()
        .filter(|result| result.decision.album_id == Some(replaced.album_id))
        .collect();
    // A file skipped as "already imported", its tracks in another new
    // file, isn't a failure.
    let failed = of_album.iter().any(|result| {
        let tracks = &result.decision.track_ids;
        result.track_file_id.is_none()
            && (tracks.is_empty()
                || tracks
                    .iter()
                    .any(|track| !replaced.imported_tracks.contains(track)))
    });
    if failed || !of_album.iter().any(|result| result.track_file_id.is_some()) {
        return Ok(());
    }
    let Some(facts): Option<AlbumImportFacts> =
        music::album_import_facts(pool, replaced.album_id).await?
    else {
        return Ok(());
    };
    let root = Path::new(&facts.artist_path)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let files =
        music::track_files(pool, &TrackFileSelection::Ids(replaced.previous.to_vec())).await?;
    for file in files {
        let kept = file.album_id != Some(replaced.album_id)
            || replaced.rejected.iter().any(|decision| {
                decision.file.path == file.path
                    || decision
                        .track_ids
                        .iter()
                        .any(|track| file.track_ids.contains(track))
            });
        if kept {
            continue;
        }
        let path = PathBuf::from(&file.path);
        let recycled = {
            let (bin, path) = (settings.recycle_bin.clone(), path.clone());
            let subfolder = recycle_subfolder(path.parent().unwrap_or(Path::new("")), &root);
            tokio::task::spawn_blocking(move || {
                if path.is_file() {
                    recycle_file(&bin, &path, &subfolder)
                } else {
                    Ok(())
                }
            })
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error)))
        };
        if let Err(error) = recycled {
            tracing::warn!(path = %path.display(), %error, "existing track file not deleted");
            continue;
        }
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        let extras = record_deleted(&mut transaction, &file, "Upgrade").await?;
        transaction.commit().await?;
        recycle_extras_of_deleted(&settings.recycle_bin, extras).await;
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

/// Lidarr's `WriteTags` after an import, by the "write audio tags"
/// setting, embedding the album's cover kept in `folders`; a failure is
/// logged, the import stands.
async fn write_tags_after_import(
    pool: &PgPool,
    folders: &Folders,
    track_file_id: i32,
    new_download: bool,
) {
    if let Err(error) =
        super::track_retag::write_file_tags(pool, folders, track_file_id, new_download).await
    {
        tracing::warn!(track_file_id, %error, "tags not written");
    }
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

    /// Only the exact tracks cut are always moved, not any file in a
    /// folder named like the staging folders (D192).
    #[test]
    fn only_cut_tracks_are_always_moved() {
        let cut = [PathBuf::from(
            "/dl/.denkeeper-split-0123/Album/01 - One.flac",
        )];
        // Never read: the mode is all this looks at.
        let folders = Folders::under(Path::new("/nonexistent"));
        let options = ImportOptions {
            replace_existing: true,
            download: None,
            mode: Mode::HardlinkOrCopy,
            folder: None,
            cut_tracks: &cut,
            always_rename: false,
            folders: &folders,
        };
        assert_eq!(transfer_mode(&options, &cut[0]), Mode::Move);
        let lookalike = Path::new("/dl/Album/.denkeeper-split/Album/01 - One.flac");
        assert_eq!(transfer_mode(&options, lookalike), Mode::HardlinkOrCopy);
        let other = Path::new("/dl/.denkeeper-split-0123/Album/02 - Two.flac");
        assert_eq!(transfer_mode(&options, other), Mode::HardlinkOrCopy);
    }
}
