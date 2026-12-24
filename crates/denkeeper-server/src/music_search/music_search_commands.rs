//! Lidarr's automatic album and artist searches (`AlbumSearchService`
//! and `ArtistSearchService`'s `AlbumSearchCommand`,
//! `MissingAlbumSearchCommand`, `CutoffUnmetAlbumSearchCommand` and
//! `ArtistSearchCommand`; D177): search
//! the indexers, decide, and grab.
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use denkeeper_db::commands::{Command, CommandError, HandlerResult, Trigger};
use denkeeper_db::sqlx::PgPool;
use denkeeper_db::{downloads, music};
use std::collections::HashSet;

use chrono::Utc;
use denkeeper_db::music::MissingAlbum;
use serde::Deserialize;

use crate::music_search::music_process::process_music_decisions;
use crate::music_search::music_release_search::{
    AliasSearch, MusicBulk, MusicTarget, load_artist, load_artist_in, music_profile,
    search_music_in,
};
use crate::search::grab::ReleaseSource;
use crate::search::release_specs::Mode;

fn database(error: denkeeper_db::sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

/// `AlbumSearchCommand`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AlbumSearchArguments {
    album_ids: Vec<i32>,
}

/// `ArtistSearchCommand`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ArtistSearchArguments {
    artist_id: i32,
}

/// `MissingAlbumSearchCommand`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MissingAlbumSearchArguments {
    artist_id: Option<i32>,
}

/// Lidarr's search criteria for a command: every album the search names,
/// monitored or not (its `MonitoredEpisodesOnly` is never set), user
/// invoked when started by hand.
fn search_mode(command: &Command) -> (Mode, ReleaseSource) {
    let user_invoked = command.trigger == Trigger::Manual;
    (
        Mode::Search {
            monitored_only: false,
            user_invoked,
        },
        if user_invoked {
            ReleaseSource::UserInvokedSearch
        } else {
            ReleaseSource::Search
        },
    )
}

/// One search of `target` for `artist_id` and its grabs, trying
/// `aliases` of the artist's aliases.
async fn search_and_grab(
    pool: &PgPool,
    artist_id: i32,
    target: MusicTarget,
    command: &Command,
    aliases: AliasSearch,
) -> Result<usize, CommandError> {
    let artist = load_artist(pool, artist_id)
        .await
        .map_err(database)?
        .ok_or_else(|| CommandError::new(format!("Artist with ID {artist_id} does not exist")))?;
    let (mode, source) = search_mode(command);
    let mut bulk = MusicBulk::load(pool).await.map_err(database)?;
    bulk.aliases = aliases;
    let decisions = search_music_in(pool, artist, target, mode, &bulk)
        .await
        .map_err(database)?;
    let processed = process_music_decisions(pool, decisions, source, None)
        .await
        .map_err(database)?;
    Ok(processed.grabbed)
}

/// `AlbumSearchCommand`: each album in turn. An album that doesn't
/// exist fails the command, as Lidarr's `GetAlbum`.
///
/// # Errors
/// Invalid arguments, a missing album or artist, or a database error.
pub async fn album_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments: AlbumSearchArguments =
        denkeeper_api::case_insensitive::from_value(command.body.clone()).map_err(|error| {
            CommandError::new(format!("Invalid AlbumSearch arguments: {error}"))
        })?;
    // Several albums: one alias each, not every one (D192).
    let aliases = if arguments.album_ids.len() > 1 {
        AliasSearch::One
    } else {
        AliasSearch::Full
    };
    let mut message = None;
    for album_id in arguments.album_ids {
        let artist_id = music::album_artist(pool, album_id)
            .await
            .map_err(database)?
            .ok_or_else(|| CommandError::new(format!("Album with ID {album_id} does not exist")))?;
        let target = MusicTarget::Album(album_id);
        let grabbed = search_and_grab(pool, artist_id, target, command, aliases).await?;
        message = Some(format!(
            "Album search completed. {grabbed} reports downloaded."
        ));
    }
    Ok(message)
}

/// `ArtistSearchCommand`: the artist's monitored albums in one search.
///
/// # Errors
/// Invalid arguments, a missing artist, or a database error.
pub async fn artist_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments: ArtistSearchArguments =
        denkeeper_api::case_insensitive::from_value(command.body.clone()).map_err(|error| {
            CommandError::new(format!("Invalid ArtistSearch arguments: {error}"))
        })?;
    let artist_id = arguments.artist_id;
    let grabbed = search_and_grab(
        pool,
        artist_id,
        MusicTarget::Artist(artist_id),
        command,
        AliasSearch::Full,
    )
    .await?;
    Ok(Some(format!(
        "Artist search completed. {grabbed} reports downloaded."
    )))
}

/// `MissingAlbumSearchCommand` (Lidarr's `AlbumSearchService`): the
/// missing albums (of one artist, when given) not in the queue, least
/// recently searched first, each searched and its decisions processed.
/// An album whose search fails is logged and skipped, as Lidarr's.
///
/// # Errors
/// Invalid arguments or a database error.
pub async fn missing_album_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments: MissingAlbumSearchArguments =
        denkeeper_api::case_insensitive::from_value(command.body.clone()).map_err(|error| {
            CommandError::new(format!("Invalid MissingAlbumSearch arguments: {error}"))
        })?;
    let albums = music::missing_albums(pool, arguments.artist_id, Utc::now().date_naive())
        .await
        .map_err(database)?;
    search_bulk(pool, albums, command).await
}

/// `CutoffUnmetAlbumSearchCommand` (Lidarr's `AlbumSearchService`): the
/// monitored albums of monitored artists with a track file below the
/// cutoff, not in the queue, searched as the missing search does. Its
/// `artistId` is ignored, as Lidarr's.
///
/// # Errors
/// A database error.
pub async fn cutoff_unmet_album_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let (profiles, qualities) = music_qualities_below_cutoff(pool).await.map_err(database)?;
    let albums = if profiles.is_empty() {
        Vec::new()
    } else {
        music::cutoff_unmet_albums(pool, true, &profiles, &qualities)
            .await
            .map_err(database)?
    };
    let albums = albums
        .into_iter()
        .map(|album| MissingAlbum {
            id: album.id,
            artist_id: album.artist_id,
            last_search_time: album.last_search_time,
        })
        .collect();
    search_bulk(pool, albums, command).await
}

/// Lidarr's `AlbumCutoffService`: each profile's qualities below its
/// cutoff (the entries before the cutoff's, or before the first allowed
/// quality's when upgrades are off), as `(profile ids, quality ids)`
/// side by side.
///
/// # Errors
/// The database's.
pub(crate) async fn music_qualities_below_cutoff(
    pool: &PgPool,
) -> Result<(Vec<i32>, Vec<i32>), denkeeper_db::sqlx::Error> {
    let definitions = music::music_quality_definitions(pool).await?;
    let mut profile_ids = Vec::new();
    let mut quality_ids = Vec::new();
    for row in music::music_quality_profiles(pool).await? {
        let profile = music_profile(&row, &definitions);
        let cutoff = if profile.upgrade_allowed {
            profile.cutoff
        } else {
            match profile.first_allowed_quality() {
                Some(quality) => quality.id,
                None => continue,
            }
        };
        let index = profile.index_of(cutoff, false).index;
        for item in profile.items.iter().take(index) {
            let qualities = item
                .quality
                .into_iter()
                .chain(item.items.iter().filter_map(|inner| inner.quality));
            for quality in qualities {
                profile_ids.push(row.id);
                quality_ids.push(quality.id);
            }
        }
    }
    Ok((profile_ids, quality_ids))
}

/// Lidarr's `SearchForBulkAlbums` after the queue's albums are left
/// out: least recently searched first, each searched and its decisions
/// processed; a failed search is logged and skipped.
async fn search_bulk(pool: &PgPool, albums: Vec<MissingAlbum>, command: &Command) -> HandlerResult {
    let queued: HashSet<i32> = downloads::music_queue_downloads(pool)
        .await
        .map_err(database)?
        .into_iter()
        .flat_map(|row| row.album_ids)
        .collect();
    let mut missing: Vec<MissingAlbum> = albums
        .into_iter()
        .filter(|album| !queued.contains(&album.id))
        .collect();
    // Lidarr's `OrderBy(LastSearchTime ?? DateTime.MinValue)`, stable.
    missing.sort_by_key(|album| album.last_search_time);
    tracing::info!(albums = missing.len(), "performing missing search");
    let (mode, source) = search_mode(command);
    let mut downloaded = 0;
    // Profiles, formats, settings and the artists' identities once for all
    // the albums; each artist's own state is still read per album.
    let mut bulk = MusicBulk::load(pool).await.map_err(database)?;
    // One alias per album, not every one: each is a request per indexer
    // (D192).
    bulk.aliases = AliasSearch::One;
    for album in &missing {
        let loaded = load_artist_in(pool, album.artist_id, &bulk.shared)
            .await
            .map_err(database)?;
        let decisions = match loaded {
            Some(artist) => {
                search_music_in(pool, artist, MusicTarget::Album(album.id), mode, &bulk).await
            }
            None => continue,
        };
        let decisions = match decisions {
            Ok(decisions) => decisions,
            Err(error) => {
                tracing::error!(album_id = album.id, %error, "unable to search for album");
                continue;
            }
        };
        downloaded += process_music_decisions(pool, decisions, source, None)
            .await
            .map_err(database)?
            .grabbed;
    }
    Ok(Some(format!(
        "Completed search for {} albums. {downloaded} reports downloaded.",
        missing.len()
    )))
}
