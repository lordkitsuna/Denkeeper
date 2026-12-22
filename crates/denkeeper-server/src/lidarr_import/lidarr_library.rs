//! Applying the plan's library (D177, 19l2): each artist added from
//! MusicBrainz with Lidarr's settings and added date, refreshed there and
//! then (its albums and tracks are what Lidarr's files link to), its
//! albums monitored as Lidarr had them with Lidarr's monitored release,
//! and its track files as Lidarr recorded them; then the import list
//! exclusions.
//!
//! No "artist added" notice is sent and nothing is searched: the artist
//! comes without add options (D177). Its usual refresh is still queued,
//! as for any added artist, for covers, auto tags and the folder scan;
//! the worker runs it, at the next start after a command-line import. An
//! artist is one unit: if adding it fails, the log says so and the next
//! goes on.

use denkeeper_db::music::{self, AlbumEdit, NewTrackFile};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use serde_json::Value;

use super::lidarr_model::{LidarrArtist, LidarrData};
use super::lidarr_plan::LidarrPlan;
use super::lidarr_run::LidarrIds;
use crate::disk;
use crate::movie_collections::queued;
use crate::music_artists::{self, ArtistAddChoices, ArtistAddError, ArtistFolder};
use crate::sonarr_import::apply_settings::ImportLog;
use crate::sonarr_import::dry_run::ImportError;
use crate::sonarr_import::import_plan::Action;

/// Adds the artists and exclusions the plan creates. Without MusicBrainz
/// no artist can be added.
///
/// # Errors
/// The database's, where nothing can go on.
pub async fn apply_music_library(
    pool: &PgPool,
    musicbrainz: Option<&MusicBrainzClient>,
    data: &LidarrData,
    plan: &LidarrPlan,
    ids: &LidarrIds,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let to_add: Vec<_> = plan
        .artists
        .iter()
        .filter(|artist| artist.item.action == Action::Create)
        .collect();
    match musicbrainz {
        None if !to_add.is_empty() => log.failed(format!(
            "{} artists: adding needs MusicBrainz, whose client couldn't be set up",
            to_add.len()
        )),
        None => {}
        Some(client) => {
            // A profile that didn't come: the music's first.
            let first_quality = music::music_quality_profiles(pool)
                .await?
                .iter()
                .map(|profile| profile.id)
                .min();
            let first_metadata = music::music_metadata_profiles(pool)
                .await?
                .iter()
                .map(|profile| profile.id)
                .min();
            let defaults = (first_quality, first_metadata);
            for planned in to_add {
                let Some(artist) = data
                    .artists
                    .iter()
                    .find(|artist| artist.id == planned.lidarr_id)
                else {
                    continue;
                };
                match add_artist(pool, client, data, ids, defaults, artist, log).await {
                    Ok(line) => log.done(format!("Artist {}: {line}", planned.item.name)),
                    Err(reason) => log.failed(format!("artist {}: {reason}", planned.item.name)),
                }
            }
        }
    }
    for (exclusion, item) in data.exclusions.iter().zip(&plan.exclusions) {
        if item.action != Action::Create {
            continue;
        }
        match music::insert_music_exclusion(pool, &exclusion.foreign_id, &exclusion.name).await {
            Ok(_) => log.done(format!("Import list exclusion {} added", item.name)),
            Err(error) => log.failed(format!("import list exclusion {}: {error}", item.name)),
        }
    }
    Ok(())
}

/// One artist: added, refreshed, its albums' monitoring and its files.
/// A line for the log, or why it failed.
async fn add_artist(
    pool: &PgPool,
    client: &MusicBrainzClient,
    data: &LidarrData,
    ids: &LidarrIds,
    (first_quality, first_metadata): (Option<i32>, Option<i32>),
    artist: &LidarrArtist,
    log: &mut ImportLog,
) -> Result<String, String> {
    let database = |error: denkeeper_db::sqlx::Error| error.to_string();
    let quality_profile_id = ids
        .quality_profiles
        .get(&artist.quality_profile_id)
        .copied()
        .or(first_quality)
        .ok_or("there is no music quality profile")?;
    let metadata_profile_id = ids
        .metadata_profiles
        .get(&artist.metadata_profile_id)
        .copied()
        .or(first_metadata)
        .ok_or("there is no metadata profile")?;
    let mut tags: Vec<i32> = artist
        .tags
        .iter()
        .filter_map(|tag| ids.tags.get(tag).copied())
        .collect();
    tags.sort_unstable();
    tags.dedup();
    let choices = ArtistAddChoices {
        folder: ArtistFolder::Path(disk::clean_path(&artist.path)),
        monitored: artist.monitored,
        monitor_new_items: artist.monitor_new_items.to_owned(),
        quality_profile_id,
        metadata_profile_id,
        tags,
        add_options: None,
    };
    let refresh = queued("RefreshArtist", Value::Null);
    let id =
        match music_artists::add_artist(pool, client, &artist.foreign_artist_id, &choices, refresh)
            .await
        {
            Ok(id) => id,
            Err(ArtistAddError::Exists) => return Ok("already in Denkeeper".to_owned()),
            Err(error) => return Err(error.to_string()),
        };
    if let Some(added) = artist.added {
        music::set_artist_added(pool, id, added)
            .await
            .map_err(database)?;
    }
    if let Err(error) = denkeeper_metadata::refresh_artist(pool, client, id).await {
        return Ok(format!(
            "added; its refresh failed ({error}): its albums' monitoring and files come with a rescan after the next refresh"
        ));
    }
    let albums = apply_albums(pool, data, artist, log)
        .await
        .map_err(database)?;
    let files = apply_track_files(pool, data, artist, log)
        .await
        .map_err(database)?;
    Ok(format!(
        "added with {albums} albums as in Lidarr and {files} track files"
    ))
}

/// Lidarr's monitoring on the albums the refresh brought; how many.
async fn apply_albums(
    pool: &PgPool,
    data: &LidarrData,
    artist: &LidarrArtist,
    log: &mut ImportLog,
) -> Result<usize, denkeeper_db::sqlx::Error> {
    let mut applied = 0;
    let mut missing = Vec::new();
    for album in data
        .albums
        .iter()
        .filter(|album| album.artist_metadata_id == artist.artist_metadata_id)
    {
        let Some(id) = music::album_id_by_foreign(pool, &album.foreign_album_id).await? else {
            missing.push(album.title.clone());
            continue;
        };
        let monitored_release = match &album.monitored_release {
            Some(foreign) => music::release_by_foreign_id(pool, foreign)
                .await?
                .filter(|release| release.album_id == id)
                .map(|release| release.id),
            None => None,
        };
        let edit = AlbumEdit {
            monitored: album.monitored,
            any_release_ok: album.any_release_ok,
            monitored_release,
        };
        if music::update_album(pool, id, &edit).await? {
            applied += 1;
        }
    }
    if !missing.is_empty() {
        log.done(format!(
            "Artist {}: {} album(s) Lidarr has aren't among MusicBrainz's for its metadata profile: {}",
            artist.name,
            missing.len(),
            missing.join(", ")
        ));
    }
    Ok(applied)
}

/// Lidarr's track files of the artist's albums, linked to the tracks
/// they hold by MusicBrainz track id; how many.
async fn apply_track_files(
    pool: &PgPool,
    data: &LidarrData,
    artist: &LidarrArtist,
    log: &mut ImportLog,
) -> Result<usize, denkeeper_db::sqlx::Error> {
    let albums: Vec<i32> = data
        .albums
        .iter()
        .filter(|album| album.artist_metadata_id == artist.artist_metadata_id)
        .map(|album| album.id)
        .collect();
    let mut added = 0;
    let mut unlinked = 0;
    for file in data
        .track_files
        .iter()
        .filter(|file| albums.contains(&file.album_id))
    {
        let tracks = music::tracks_by_foreign_ids(pool, &file.foreign_track_ids).await?;
        let Some(album_id) = tracks.first().map(|track| track.album_id) else {
            unlinked += 1;
            continue;
        };
        let new = NewTrackFile {
            album_id: Some(album_id),
            path: file.path.clone(),
            size: file.size,
            modified: file
                .modified
                .or(file.date_added)
                .unwrap_or_else(chrono::Utc::now),
            original_file_path: file.original_file_path.clone(),
            scene_name: file.scene_name.clone(),
            release_group: file.release_group.clone(),
            quality_id: file.quality_id,
            revision_version: i16::try_from(file.revision_version).unwrap_or(1),
            revision_real: i16::try_from(file.revision_real).unwrap_or(0),
            revision_is_repack: file.revision_is_repack,
            indexer_flags: file.indexer_flags,
            media_info: file.media_info.clone(),
            track_ids: tracks
                .iter()
                .filter(|track| track.album_id == album_id)
                .map(|track| track.id)
                .collect(),
        };
        let mut transaction = pool.begin().await?;
        if music::track_file_at(&mut transaction, &file.path)
            .await?
            .is_some()
        {
            continue;
        }
        let id = new.insert(&mut transaction).await?;
        if let Some(date_added) = file.date_added {
            music::set_track_file_date_added(&mut transaction, id, date_added).await?;
        }
        transaction.commit().await?;
        added += 1;
    }
    if unlinked > 0 {
        log.done(format!(
            "Artist {}: {unlinked} track file(s) hold no track MusicBrainz lists now; the folder scan finds them",
            artist.name
        ));
    }
    Ok(added)
}
