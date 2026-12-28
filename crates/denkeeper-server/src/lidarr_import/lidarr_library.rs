//! Applying the plan's library (D177, 19l2): each artist added from
//! MusicBrainz with Lidarr's settings and added date, refreshed there and
//! then (its albums and tracks are what Lidarr's files link to), its
//! albums monitored as Lidarr had them with Lidarr's monitored release,
//! and its track files as Lidarr recorded them; then the import list
//! exclusions.
//!
//! No "artist added" notice is sent and nothing is searched: the artist
//! comes without add options (D177). Its usual refresh is still queued,
//! as for any added artist, for covers, auto tags and the folder scan,
//! but only once its track files are in, so that the scan can't record
//! them first; the worker runs it, at the next start after a
//! command-line import. An
//! artist is one unit: if adding it fails, the log says so and the next
//! goes on. An import from the page stages its artists
//! ([`stage_music_library`]) and the background job adds them
//! ([`add_staged`], D194).

use denkeeper_db::commands;
use denkeeper_db::commands::command_names;
use denkeeper_db::imports::{ClaimedItem, ItemStep};
use denkeeper_db::music::{self, AlbumEdit, NewTrackFile};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use serde_json::Value;

use super::lidarr_model::{LidarrAlbum, LidarrArtist, LidarrData, LidarrTrackFile};
use super::lidarr_plan::LidarrPlan;
use super::lidarr_run::LidarrIds;
use crate::command_queue::queued;
use crate::disk;
use crate::import_job::library_job::{ItemPlace, ItemResult};
use crate::music_artists::{self, ArtistAddChoices, ArtistAddError, ArtistFolder};
use crate::upstream_import::import_error::ImportError;
use crate::upstream_import::import_log::ImportLog;
use crate::upstream_import::plan_item::Action;
use crate::upstream_import::shared_apply;

/// An artist staged for adding (D194, 22c): Lidarr's, its albums and
/// track files as Lidarr has them, Lidarr's ids as Denkeeper's, and the
/// music's first profiles for one whose profile didn't come.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StagedArtist {
    /// The plan's name for it.
    pub name: String,
    pub artist: LidarrArtist,
    pub albums: Vec<LidarrAlbum>,
    pub track_files: Vec<LidarrTrackFile>,
    pub ids: LidarrIds,
    pub first_quality: Option<i32>,
    pub first_metadata: Option<i32>,
}

/// Adds the artists and exclusions the plan creates, one after another.
/// Without MusicBrainz no artist can be added.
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
    let staged = stage_music_library(pool, musicbrainz.is_some(), data, plan, ids, log).await?;
    if let Some(client) = musicbrainz {
        for artist in staged {
            add_staged_artist(pool, client, artist, ItemPlace::INLINE)
                .await
                .into_log(log);
        }
    }
    apply_music_exclusions(pool, data, plan, log).await;
    Ok(())
}

/// The artists the plan creates, each with what adding it needs.
/// Without MusicBrainz (`has_musicbrainz` false) there are none, and the
/// log says why.
///
/// # Errors
/// The database's.
pub async fn stage_music_library(
    pool: &PgPool,
    has_musicbrainz: bool,
    data: &LidarrData,
    plan: &LidarrPlan,
    ids: &LidarrIds,
    log: &mut ImportLog,
) -> Result<Vec<StagedArtist>, ImportError> {
    let to_add: Vec<_> = plan
        .artists
        .iter()
        .filter(|artist| artist.item.action == Action::Create)
        .collect();
    if to_add.is_empty() {
        return Ok(Vec::new());
    }
    if !has_musicbrainz {
        log.failed(format!(
            "{} artists: adding needs MusicBrainz, whose client couldn't be set up",
            to_add.len()
        ));
        return Ok(Vec::new());
    }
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
    let mut staged = Vec::new();
    for planned in to_add {
        let Some(artist) = data
            .artists
            .iter()
            .find(|artist| artist.id == planned.lidarr_id)
        else {
            continue;
        };
        let albums: Vec<LidarrAlbum> = data
            .albums
            .iter()
            .filter(|album| album.artist_metadata_id == artist.artist_metadata_id)
            .cloned()
            .collect();
        let track_files = data
            .track_files
            .iter()
            .filter(|file| albums.iter().any(|album| album.id == file.album_id))
            .cloned()
            .collect();
        staged.push(StagedArtist {
            name: planned.item.name.clone(),
            artist: artist.clone(),
            albums,
            track_files,
            ids: ids.clone(),
            first_quality,
            first_metadata,
        });
    }
    Ok(staged)
}

/// The import list exclusions the plan creates.
pub async fn apply_music_exclusions(
    pool: &PgPool,
    data: &LidarrData,
    plan: &LidarrPlan,
    log: &mut ImportLog,
) {
    for (exclusion, item) in data.exclusions.iter().zip(&plan.exclusions) {
        if item.action != Action::Create {
            continue;
        }
        match music::insert_music_exclusion(pool, &exclusion.foreign_id, &exclusion.name).await {
            Ok(_) => log.done(format!("Import list exclusion {} added", item.name)),
            Err(error) => log.failed(format!("import list exclusion {}: {error}", item.name)),
        }
    }
}

/// Adds one artist staged by [`stage_music_library`] and kept as JSON:
/// the background job's unit. An artist an earlier try added goes on
/// from the step it reached, on the artist that try made.
pub async fn add_staged(
    pool: &PgPool,
    client: &MusicBrainzClient,
    item: &ClaimedItem,
) -> ItemResult {
    match serde_json::from_value::<StagedArtist>(item.payload.clone()) {
        Ok(artist) => add_staged_artist(pool, client, artist, ItemPlace::of(item)).await,
        Err(error) => ItemResult::failed(format!("its staged data is unreadable: {error}")),
    }
}

async fn add_staged_artist(
    pool: &PgPool,
    client: &MusicBrainzClient,
    staged: StagedArtist,
    place: ItemPlace,
) -> ItemResult {
    let data = LidarrData {
        albums: staged.albums,
        track_files: staged.track_files,
        ..LidarrData::default()
    };
    let defaults = (staged.first_quality, staged.first_metadata);
    let mut log = ImportLog::default();
    let added = match (place.step, place.resumed()) {
        (ItemStep::Finished, _) => Ok("an earlier try finished adding it".to_owned()),
        (_, Some(id)) => {
            finish_artist(pool, client, &data, &staged.artist, id, place, &mut log).await
        }
        (_, None) => {
            let target = ArtistToAdd {
                artist: &staged.artist,
                ids: &staged.ids,
                defaults,
            };
            add_artist(pool, client, &data, &target, place, &mut log).await
        }
    };
    match added {
        Ok(line) => log.done(format!("Artist {}: {line}", staged.name)),
        Err(reason) => log.failed(format!("artist {}: {reason}", staged.name)),
    }
    ItemResult::from_log(log)
}

/// One artist to add: Lidarr's, with Lidarr's ids as Denkeeper's and
/// the music's first quality and metadata profiles for one whose
/// profiles didn't come.
struct ArtistToAdd<'a> {
    artist: &'a LidarrArtist,
    ids: &'a LidarrIds,
    defaults: (Option<i32>, Option<i32>),
}

/// One artist: added, recorded as the item's step (`place`), then filled
/// in ([`fill_artist`]). A line for the log, or why it failed.
async fn add_artist(
    pool: &PgPool,
    client: &MusicBrainzClient,
    data: &LidarrData,
    target: &ArtistToAdd<'_>,
    place: ItemPlace,
    log: &mut ImportLog,
) -> Result<String, String> {
    let ArtistToAdd {
        artist,
        ids,
        defaults: (first_quality, first_metadata),
    } = *target;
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
    let tags = shared_apply::mapped_ids(&artist.tags, &ids.tags);
    let choices = ArtistAddChoices {
        folder: ArtistFolder::Path(disk::clean_path(&artist.path)),
        monitored: artist.monitored,
        monitor_new_items: artist.monitor_new_items.clone(),
        quality_profile_id,
        metadata_profile_id,
        tags,
        add_options: None,
    };
    let id = match music_artists::add_imported_artist(
        pool,
        client,
        &artist.foreign_artist_id,
        &choices,
        place,
    )
    .await
    {
        Ok(id) => id,
        Err(ArtistAddError::Exists) => {
            // Added outside this import (an earlier try's is found by
            // the item's step): its refresh is queued now, so the artist
            // isn't left without its first refresh and scan.
            if let Some(existing) = music::artist_id_by_foreign(pool, &artist.foreign_artist_id)
                .await
                .map_err(database)?
            {
                queue_refresh(pool, existing).await?;
            }
            return Ok("already in Denkeeper (added outside this import)".to_owned());
        }
        Err(error) => return Err(error.to_string()),
    };
    fill_artist(pool, client, data, artist, id, place, log).await
}

/// Goes on with the artist an earlier try added (`id`): filled in
/// unless it was deleted since.
async fn finish_artist(
    pool: &PgPool,
    client: &MusicBrainzClient,
    data: &LidarrData,
    artist: &LidarrArtist,
    id: i32,
    place: ItemPlace,
    log: &mut ImportLog,
) -> Result<String, String> {
    if music::artist_for_refresh(pool, id)
        .await
        .map_err(|error| error.to_string())?
        .is_none()
    {
        return Ok(
            "deleted from Denkeeper since an earlier try added it; not added again".to_owned(),
        );
    }
    fill_artist(pool, client, data, artist, id, place, log).await
}

/// Queues the first refresh of an artist already in Denkeeper.
async fn queue_refresh(pool: &PgPool, artist_id: i32) -> Result<(), String> {
    let refresh = music_artists::new_artist_refresh(
        queued(command_names::REFRESH_ARTIST, Value::Null),
        artist_id,
    );
    match commands::push(pool, &refresh).await {
        Ok(_) => Ok(()),
        Err(error) => Err(format!(
            "added, but its refresh couldn't be queued ({error}); refresh it to finish"
        )),
    }
}

/// An added artist's added date, refresh, albums' monitoring and track
/// files as Lidarr has them, then its first refresh (covers, auto tags,
/// the folder scan), as for any added artist, queued with the item's
/// last step: only once Lidarr's track files are in, so that its scan
/// can't record them first without Lidarr's quality, release group and
/// dates. Each part can run again. A failed refresh fails the item, left
/// to be finished from here when the import is run again. A line for the
/// log, or why it failed.
async fn fill_artist(
    pool: &PgPool,
    client: &MusicBrainzClient,
    data: &LidarrData,
    artist: &LidarrArtist,
    id: i32,
    place: ItemPlace,
    log: &mut ImportLog,
) -> Result<String, String> {
    let database = |error: denkeeper_db::sqlx::Error| error.to_string();
    if let Some(added) = artist.added {
        music::set_artist_added(pool, id, added)
            .await
            .map_err(database)?;
    }
    denkeeper_metadata::refresh_artist(pool, client, id, &music_artists::AlbumDeleteNotices)
        .await
        .map_err(|error| {
            format!(
                "added, but its refresh from MusicBrainz failed ({error}); its albums' monitoring and track files come when the import is run again"
            )
        })?;
    let albums = apply_albums(pool, data, artist, log)
        .await
        .map_err(database)?;
    let files = apply_track_files(pool, data, artist, log)
        .await
        .map_err(database)?;
    let refresh =
        music_artists::new_artist_refresh(queued(command_names::REFRESH_ARTIST, Value::Null), id);
    let queue_failed = |error: denkeeper_db::sqlx::Error| {
        format!(
            "added, but its refresh couldn't be queued ({error}); it is finished when the import is run again"
        )
    };
    let mut transaction = pool.begin().await.map_err(queue_failed)?;
    commands::push_in(&mut transaction, &refresh)
        .await
        .map_err(queue_failed)?;
    place
        .mark_finished(&mut transaction)
        .await
        .map_err(queue_failed)?;
    transaction.commit().await.map_err(queue_failed)?;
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
    // Paths Denkeeper has a record of already: kept as they are.
    let mut recorded = 0;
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
            recorded += 1;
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
    if recorded > 0 {
        log.done(format!(
            "Artist {}: {recorded} track file(s) were recorded here already (a scan found them first); kept as recorded, without Lidarr's quality, release group and dates",
            artist.name
        ));
    }
    Ok(added)
}
