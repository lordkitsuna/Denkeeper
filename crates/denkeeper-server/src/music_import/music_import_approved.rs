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
    self, AlbumImportFacts, MusicExtraFile, NewMusicHistory, NewTrackFile, ReleaseNaming,
    TrackFileRow, TrackFileSelection,
};
use denkeeper_db::sqlx::{self, Acquire, PgPool};
use denkeeper_notifications::{Event, NoticeDownload};
use denkeeper_organizer::track_file_name_builder::MusicNamingConfig;
use denkeeper_parser::music_title_parser::ParsedAlbumInfo;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::music_profiles::music_quality_model;
use denkeeper_profiles::quality_profile::QualityProfile;
use serde_json::{Map, Value};

use crate::import::file_attributes::{after_placing, missing_folders};
use crate::import::recycle_bin::recycle_file;
use crate::import::transfer::{self, Mode};
use crate::music_import::music_extras::{
    TrackExtrasSource, import_track_extras, recycle_extras_of_deleted, recycle_music_extras,
};
use crate::music_import::music_import_decision::MusicImportDecision;
use crate::music_import::track_file_deletion::record_deleted;
use crate::music_import::track_naming::{TrackNaming, track_file_path};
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
    /// Lidarr's "replace existing files": the albums' files go first.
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
        // Dry run (D178): nothing replaced or chosen before the planned
        // imports.
        if crate::dry_run::active() {
            continue;
        }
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
    // Lidarr's `AlbumImportedEvent` per album with an import; its
    // notification only for a "new download", which Lidarr passes as
    // "replace existing".
    if options.replace_existing {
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
        write_tags_after_import(pool, id, false).await;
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
    let placed = {
        let (source, destination, artist_path) =
            (source.clone(), destination.clone(), artist_path.clone());
        let mode = transfer_mode(context.options, &source);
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
    let (file_id, old_extras, transaction) =
        match record_import(pool, context, decision, &record, &old_files).await {
            Ok(recorded) => recorded,
            Err(error) => {
                transfer::abandon(&temporary);
                return Err(error);
            }
        };
    let bin = context.settings.recycle_bin.clone();
    let (same_name, old_paths): (Vec<PathBuf>, Vec<PathBuf>) = old_files
        .iter()
        .map(|old| PathBuf::from(&old.path))
        .partition(|old| *old == destination);
    let mode = transfer_mode(context.options, &source);
    // The file takes its name before the record is committed, so an
    // import is never recorded without its file in place. One of the same
    // name is set aside first, so it isn't overwritten, and recycled after
    // the commit (D181).
    let named = {
        let destination = destination.clone();
        let set_aside = !same_name.is_empty();
        tokio::task::spawn_blocking(move || {
            transfer::take_name(&temporary, &destination, set_aside)
        })
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
    };
    let aside = match named {
        Ok(aside) => aside,
        Err(error) => {
            drop(transaction);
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
    if let Err(error) = transaction.commit().await {
        tracing::error!(path = %destination.display(), %error, "imported track file in place but not recorded");
        if let Some(aside) = aside {
            let _ = tokio::task::spawn_blocking(move || aside.restore()).await;
        }
        return Err(error);
    }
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
        // Lidarr's file date is the album's release date.
        let release_date = naming
            .release_date
            .map(|date| date.and_time(NaiveTime::MIN).and_utc());
        let made_artist_folder = made_folders.contains(&artist_path);
        let made_album_folder = destination.parent().is_some_and(|folder| {
            folder != artist_path && made_folders.iter().any(|made| made == folder)
        });
        let settings = context.settings.clone();
        let placed = destination.clone();
        let _ = tokio::task::spawn_blocking(move || {
            after_placing(&settings, &placed, release_date, &made_folders);
        })
        .await;
        // Lidarr's `UpgradeTrackFile` tags a new download once moved.
        write_tags_after_import(pool, file_id, true).await;
        if let Some(artist_id) = decision.artist_id {
            let extras = TrackExtrasSource {
                artist_id,
                artist_path: artist_path.clone(),
                album_id: record.album_id,
                track_file_id: file_id,
                track_file_path: destination,
                source,
                read_only: mode != Mode::Move,
            };
            if let Err(error) = import_track_extras(pool, context.settings, extras).await {
                tracing::warn!(%error, "extra files of an imported track not recorded");
            }
            if let Err(error) = crate::metadata_files::music_writer::write_imported_track(
                pool,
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

/// In one transaction: the replaced files' records go with Lidarr's
/// `trackFileDeleted` history (reason `Upgrade`), the new one is recorded
/// with its `trackFileImported` history per track. The new record's id
/// and the replaced files' extras, to recycle; the transaction is
/// returned uncommitted, for the caller to commit once the file has its
/// name.
async fn record_import(
    pool: &PgPool,
    context: &Context<'_>,
    decision: &MusicImportDecision,
    record: &NewTrackFile,
    old_files: &[TrackFileRow],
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
    Ok((file_id, old_extras, transaction))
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
/// Where in the recycle bin a file from `folder` goes: its place under
/// the artists' `root`, or, for a folder outside it, the folder's own
/// name (a whole absolute path would make the join leave the bin).
fn recycle_subfolder(folder: &Path, root: &Path) -> String {
    match folder.strip_prefix(root) {
        Ok(relative) => relative.to_string_lossy().into_owned(),
        Err(_) => folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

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
                let subfolder = recycle_subfolder(folder, &root);
                if let Err(error) = recycle_file(&bin, &path, &subfolder) {
                    tracing::warn!(path = %path.display(), %error, "existing track file not deleted");
                }
            }
        })
        .await;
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
/// setting; a failure is logged, the import stands.
async fn write_tags_after_import(pool: &PgPool, track_file_id: i32, new_download: bool) {
    if let Err(error) = super::track_retag::write_file_tags(pool, track_file_id, new_download).await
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
        let options = ImportOptions {
            replace_existing: true,
            download: None,
            mode: Mode::HardlinkOrCopy,
            folder: None,
            cut_tracks: &cut,
            always_rename: false,
        };
        assert_eq!(transfer_mode(&options, &cut[0]), Mode::Move);
        let lookalike = Path::new("/dl/Album/.denkeeper-split/Album/01 - One.flac");
        assert_eq!(transfer_mode(&options, lookalike), Mode::HardlinkOrCopy);
        let other = Path::new("/dl/.denkeeper-split-0123/Album/02 - Two.flac");
        assert_eq!(transfer_mode(&options, other), Mode::HardlinkOrCopy);
    }
}
