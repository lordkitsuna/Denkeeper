//! Renaming track files (Lidarr's `RenameTrackFileService`: its
//! previews, `RenameFilesCommand` and `RenameArtistCommand`, with
//! `TrackFileMovingService.MoveTrackFile`; D177): each file moved to the
//! place the naming settings give it, recorded with `trackFileRenamed`
//! history.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::NaiveTime;
use denkeeper_db::music::{
    self, ArtistJudgeRow, NewMusicHistory, ReleaseNaming, TrackFileRow, TrackFileSelection,
};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_notifications::Event;
use denkeeper_organizer::track_file_name_builder::MusicNamingConfig;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::quality_profile::QualityProfile;
use serde_json::{Map, Value};

use crate::import::rename::{RenameResult, move_file, remove_empty_subfolders};
use crate::music_import::track_naming::{TrackNaming, track_file_path};
use crate::music_search::music_grab::music_flag_names;
use crate::music_search::music_release_search::music_profile;
use crate::notifications::notice_builder;

/// A file whose place would change (Lidarr's `RenameTrackFilePreview`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackRenamePreview {
    pub artist_id: i32,
    pub album_id: i32,
    /// The file's tracks' absolute numbers.
    pub track_numbers: Vec<i32>,
    pub track_file_id: i32,
    pub existing_path: String,
    pub new_path: String,
}

/// What naming an artist's files reads, loaded once.
struct ArtistNaming {
    artist: ArtistJudgeRow,
    config: MusicNamingConfig,
    definitions: Vec<music::MusicQualityDefinitionRow>,
    formats: Vec<CustomFormat>,
    profile: Option<QualityProfile>,
    releases: HashMap<i32, Option<ReleaseNaming>>,
}

impl ArtistNaming {
    /// `None` when there is no such artist.
    async fn load(pool: &PgPool, artist_id: i32) -> Result<Option<Self>, sqlx::Error> {
        let Some(artist) = music::artist_judge_row(pool, artist_id).await? else {
            return Ok(None);
        };
        let definitions = music::music_quality_definitions(pool).await?;
        let profile = music::music_quality_profiles(pool)
            .await?
            .iter()
            .find(|profile| profile.id == artist.quality_profile_id)
            .map(|profile| music_profile(profile, &definitions));
        Ok(Some(Self {
            artist,
            config: music::music_naming_config(pool).await?,
            definitions,
            formats: denkeeper_db::profiles::formats_in(pool, Library::Music).await?,
            profile,
            releases: HashMap::new(),
        }))
    }

    /// The file's release and its place there; `None` for a file of no
    /// track (Lidarr warns and skips it) or of empty formats.
    async fn place_of(
        &mut self,
        pool: &PgPool,
        file: &TrackFileRow,
    ) -> Result<Option<(ReleaseNaming, PathBuf)>, sqlx::Error> {
        let Some(first) = file.track_ids.first() else {
            tracing::warn!(path = %file.path, "file is not linked to any tracks");
            return Ok(None);
        };
        let Some(release_id) = music::release_of_track(pool, *first).await? else {
            return Ok(None);
        };
        let release = match self.releases.entry(release_id) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(music::release_naming(pool, release_id).await?)
            }
        };
        let Some(release) = release.as_ref() else {
            return Ok(None);
        };
        let naming = TrackNaming {
            config: &self.config,
            definitions: &self.definitions,
            formats: &self.formats,
            profile: self.profile.as_ref(),
        };
        Ok(track_file_path(naming, release, file).map(|path| (release.clone(), path)))
    }
}

/// Lidarr's `GetRenamePreviews`: the artist's files (one album's, when
/// given) whose place would change; by album and first track number,
/// both descending. `None` when there is no such artist.
///
/// # Errors
/// The database's.
pub async fn track_rename_previews(
    pool: &PgPool,
    artist_id: i32,
    album_id: Option<i32>,
) -> Result<Option<Vec<TrackRenamePreview>>, sqlx::Error> {
    let Some(mut naming) = ArtistNaming::load(pool, artist_id).await? else {
        return Ok(None);
    };
    let selection = match album_id {
        Some(album_id) => TrackFileSelection::Albums(vec![album_id]),
        None => TrackFileSelection::Artist(artist_id),
    };
    let mut previews = Vec::new();
    for file in music::track_files(pool, &selection).await? {
        let Some((release, new_path)) = naming.place_of(pool, &file).await? else {
            continue;
        };
        let new_path = new_path.to_string_lossy().into_owned();
        if new_path == file.path {
            continue;
        }
        previews.push(TrackRenamePreview {
            artist_id,
            album_id: release.album_id,
            track_numbers: release
                .tracks
                .iter()
                .filter(|(id, _)| file.track_ids.contains(id))
                .map(|(_, track)| track.absolute_track_number)
                .collect(),
            track_file_id: file.id,
            existing_path: file.path.clone(),
            new_path,
        });
    }
    let first = |preview: &TrackRenamePreview| preview.track_numbers.first().copied();
    previews.sort_by(|a, b| {
        b.album_id
            .cmp(&a.album_id)
            .then_with(|| first(b).cmp(&first(a)))
    });
    Ok(Some(previews))
}

/// Lidarr's `RenameFiles`: each of the artist's files (those of `only`,
/// when given) moved to its place; one already there is left, one whose
/// place is taken or whose file is gone is skipped with a warning. Each
/// move is recorded with `trackFileRenamed` history; the artist's empty
/// folders go after. `None` when there is no such artist.
///
/// # Errors
/// The database's.
pub async fn rename_track_files(
    pool: &PgPool,
    artist_id: i32,
    only: Option<&[i32]>,
) -> Result<Option<RenameResult>, sqlx::Error> {
    let Some(mut naming) = ArtistNaming::load(pool, artist_id).await? else {
        return Ok(None);
    };
    let media = crate::media_settings::music_placing(pool).await?;
    let artist_path = PathBuf::from(&naming.artist.path);
    let mut renamed = 0;
    let mut renamed_files = Vec::new();
    for file in music::track_files(pool, &TrackFileSelection::Artist(artist_id)).await? {
        if only.is_some_and(|ids| !ids.contains(&file.id)) {
            continue;
        }
        let Some((release, to)) = naming.place_of(pool, &file).await? else {
            continue;
        };
        let from = PathBuf::from(&file.path);
        if to == from {
            tracing::debug!(path = %file.path, "file not renamed, source and destination are the same");
            continue;
        }
        if crate::dry_run::active() {
            crate::dry_run::plan_paths(
                pool,
                Library::Music,
                crate::dry_run::PlannedKind::Rename,
                &naming.artist.name,
                &from,
                &to,
            )
            .await;
            continue;
        }
        let moved = {
            let (from, to, artist_path) = (from.clone(), to.clone(), artist_path.clone());
            tokio::task::spawn_blocking(move || {
                if !from.is_file() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "track file path does not exist",
                    ));
                }
                let made = crate::import::file_attributes::missing_folders(&artist_path, &to);
                move_file(&from, &to).map(|()| made)
            })
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error)))
        };
        let made_folders = match moved {
            Ok(made) => made,
            Err(error) => {
                tracing::warn!(from = %from.display(), to = %to.display(), %error, "track file not renamed");
                continue;
            }
        };
        let new_path = to.to_string_lossy().into_owned();
        if let Err(error) = record(pool, &file, &new_path).await {
            // The row still names the old path: put the file back.
            if let Err(back) = std::fs::rename(&to, &from) {
                tracing::error!(from = %to.display(), to = %from.display(), %back, "renamed track file not moved back");
            }
            return Err(error);
        }
        let mut notice_file = notice_builder::track_notice_file(&file);
        notice_file.previous_path = Some(file.path.clone());
        notice_file.path.clone_from(&new_path);
        renamed_files.push(notice_file);
        // Lidarr's file date (the album's release) and permissions.
        let release_date = release
            .release_date
            .map(|date| date.and_time(NaiveTime::MIN).and_utc());
        let settings = media.clone();
        let _ = tokio::task::spawn_blocking(move || {
            crate::import::file_attributes::after_placing(
                &settings,
                &to,
                release_date,
                &made_folders,
            );
        })
        .await;
        renamed += 1;
    }
    if renamed > 0 {
        // Lidarr's `ArtistRenamedEvent`: the extras follow their files
        // (before the empty folders go, so those they leave go too).
        crate::music_import::music_extras::move_extras_after_rename(pool, artist_id, &artist_path)
            .await?;
        crate::metadata_files::music_writer::move_music_metadata_after_rename(
            pool,
            artist_id,
            &artist_path,
        )
        .await?;
        let folder = artist_path.clone();
        let _ = tokio::task::spawn_blocking(move || remove_empty_subfolders(&folder)).await;
        let mut transaction = pool.begin().await?;
        let mut notice =
            notice_builder::artist_notice(&mut transaction, Event::Rename, artist_id, &[]).await?;
        notice.files = renamed_files;
        notice_builder::queue(&mut transaction, &notice).await?;
        transaction.commit().await?;
    }
    Ok(Some(RenameResult {
        title: naming.artist.name.clone(),
        renamed,
    }))
}

/// The new path and Lidarr's `trackFileRenamed` history for each of the
/// file's tracks, one transaction.
async fn record(pool: &PgPool, file: &TrackFileRow, new_path: &str) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    music::set_track_file_path(&mut transaction, file.id, new_path).await?;
    if let Some(artist_id) = file.artist_id {
        let mut data = Map::new();
        data.insert("sourcePath".to_owned(), Value::from(file.path.as_str()));
        data.insert("path".to_owned(), Value::from(new_path));
        if let Some(group) = &file.release_group {
            data.insert("releaseGroup".to_owned(), Value::from(group.as_str()));
        }
        data.insert("size".to_owned(), Value::from(file.size.to_string()));
        data.insert(
            "indexerFlags".to_owned(),
            Value::from(music_flag_names(file.indexer_flags)),
        );
        let data = Value::Object(data);
        for track_id in &file.track_ids {
            NewMusicHistory {
                artist_id,
                album_id: file.album_id,
                track_id: Some(*track_id),
                event_type: "trackFileRenamed",
                quality_id: file.quality_id,
                revision_version: file.revision_version,
                revision_real: file.revision_real,
                revision_is_repack: file.revision_is_repack,
                source_title: file.path.clone(),
                download_id: None,
                data: data.clone(),
            }
            .insert(&mut transaction)
            .await?;
        }
    }
    transaction.commit().await
}
