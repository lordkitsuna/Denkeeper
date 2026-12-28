//! Artists added and refreshed (D177): Lidarr's `AddArtistService` (the
//! folder, the clean and sort names, the refresh queued with the add),
//! `RefreshArtistCommand` with `ShouldRefreshArtist`, and the add options
//! applied after an artist's first refresh and the scan of its folder
//! (`ArtistScannedHandler`, `AlbumMonitoredService`).
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use std::sync::Arc;

use chrono::{Days, NaiveDate, Utc};
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Command, CommandError, HandlerResult, NewCommand, Registry};
use denkeeper_db::library;
use denkeeper_db::music::{self, ArtistView, NewArtist, StoredAlbum};
use denkeeper_db::sqlx::{self, PgConnection, PgPool};
use denkeeper_metadata::cover_art::CoverArtClient;
use denkeeper_metadata::musicbrainz::mb_client::{MusicBrainzClient, MusicBrainzError};
use denkeeper_metadata::{
    AddedAlbum, AlbumDetails, AlbumRefreshOutcome, MusicArtist, map_artist, metadata_input,
};
use denkeeper_organizer::track_file_name_builder::{self, MusicNamingConfig, NamingArtist};
use denkeeper_parser::music_title::{clean_artist_name, normalize_artist_title};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::folders::Folders;
use crate::import_job::library_job::ItemPlace;
use crate::music_import::music_disk_scan::{FilterFiles, RescanFoldersArguments, queue_rescan};
use crate::{disk, music_covers};

/// Where a new artist's folder goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtistFolder {
    /// A path the caller has checked.
    Path(String),
    /// A root folder: the artist's name goes under it, and the path is
    /// checked.
    Root(String),
}

/// The user's settings for a new artist.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistAddChoices {
    pub folder: ArtistFolder,
    pub monitored: bool,
    /// `all`, `none` or `new`.
    pub monitor_new_items: String,
    pub quality_profile_id: i32,
    pub metadata_profile_id: i32,
    pub tags: Vec<i32>,
    /// Lidarr's `AddArtistOptions`, kept until the first refresh.
    pub add_options: Option<Value>,
}

/// Why an artist wasn't added.
#[derive(Debug, thiserror::Error)]
pub enum ArtistAddError {
    #[error("This artist has already been added.")]
    Exists,
    #[error("An artist with this ID was not found")]
    NotFound,
    #[error("MusicBrainz lookup failed: {0}")]
    MusicBrainz(MusicBrainzError),
    /// Upstream's validator name, its message and the path.
    #[error("{1}")]
    Path(&'static str, String, String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Lidarr's artist path rules (`ArtistController`'s shared ones): a valid
/// path, not a root folder, not another artist's (`except` is the
/// artist being edited), not above one, not a system folder.
#[must_use]
pub fn artist_path_failure(
    raw: &str,
    roots: &[String],
    artists: &[(i32, String)],
    except: Option<i32>,
) -> Option<(&'static str, String)> {
    if !disk::is_valid_path(raw) {
        return Some(("PathValidator", format!("Invalid Path: '{raw}'")));
    }
    let path = disk::clean_path(raw);
    if roots.contains(&path) {
        return Some((
            "RootFolderValidator",
            format!("Path '{path}' is already configured as a root folder"),
        ));
    }
    if artists
        .iter()
        .any(|(id, existing)| Some(*id) != except && *existing == path)
    {
        return Some((
            "ArtistPathValidator",
            format!("Path '{path}' is already configured for an existing artist"),
        ));
    }
    if artists
        .iter()
        .any(|(_, existing)| disk::is_parent_path(&path, existing))
    {
        return Some((
            "ArtistAncestorValidator",
            format!("Path '{path}' is an ancestor of an existing artist"),
        ));
    }
    if let Some((relation, folder)) = disk::system_folder(&path) {
        return Some((
            "SystemFolderValidator",
            format!("Path '{path}' is {relation} system folder {folder}"),
        ));
    }
    None
}

/// Every root folder of any library, cleaned.
pub async fn all_root_paths(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    let mut roots: Vec<String> = music::music_root_folders(pool)
        .await?
        .into_iter()
        .map(|root| root.path)
        .collect();
    roots.extend(
        library::root_folders(pool)
            .await?
            .into_iter()
            .map(|root| root.path),
    );
    roots.extend(
        library::movie_root_folders(pool)
            .await?
            .into_iter()
            .map(|root| root.path),
    );
    Ok(roots)
}

/// Every artist's id and cleaned path.
pub async fn artist_paths(pool: &PgPool) -> Result<Vec<(i32, String)>, sqlx::Error> {
    Ok(music::artist_views(pool, None)
        .await?
        .into_iter()
        .map(|artist| (artist.id, disk::clean_path(&artist.path)))
        .collect())
}

/// Lidarr's `GetArtistFolder`: the artist's folder by the naming
/// settings' artist folder format.
#[must_use]
pub fn artist_folder(config: &MusicNamingConfig, artist: &MusicArtist) -> String {
    track_file_name_builder::artist_folder(
        config,
        &NamingArtist {
            name: artist.name.clone(),
            sort_name: artist.sort_name.clone(),
            disambiguation: Some(artist.disambiguation.clone()),
            genres: artist.genres.clone(),
            foreign_artist_id: artist.foreign_artist_id.clone(),
        },
    )
}

/// Lidarr's `SetPropertiesAndValidate` path: the folder under the root,
/// then with the disambiguation, then numbered, while another artist has
/// it.
fn unique_path(base: &str, disambiguation: &str, taken: &[(i32, String)]) -> String {
    let exists = |path: &str| taken.iter().any(|(_, existing)| existing == path);
    let mut path = base.to_owned();
    if !exists(&path) {
        return path;
    }
    if !disambiguation.trim().is_empty() {
        path = format!("{path} ({disambiguation})");
    }
    if exists(&path) {
        let stem = path.clone();
        let mut number = 1;
        loop {
            path = format!("{stem} ({number})");
            if !exists(&path) {
                break;
            }
            number += 1;
        }
    }
    path
}

/// Lidarr's `AddArtist`: MusicBrainz's artist, the folder under a root
/// folder, and in one transaction the artist stored and `refresh` queued
/// for it (its body becomes the new artist's `RefreshArtist` arguments).
/// The new id.
///
/// # Errors
/// Already in the library, unknown to MusicBrainz, MusicBrainz failing,
/// a path breaking upstream's rules, or the database's.
pub async fn add_artist(
    pool: &PgPool,
    client: &MusicBrainzClient,
    foreign_artist_id: &str,
    choices: &ArtistAddChoices,
    refresh: NewCommand,
) -> Result<i32, ArtistAddError> {
    store_artist(
        pool,
        client,
        foreign_artist_id,
        choices,
        Some(refresh),
        ItemPlace::INLINE,
    )
    .await
}

/// [`add_artist`] for an artist the Lidarr import brings over, with no
/// refresh queued: the import queues it ([`new_artist_refresh`]) once
/// Lidarr's track files are in, so that the refresh's folder scan can't
/// record them first without Lidarr's quality, release group and dates.
/// The import item's step (`place`) is recorded with the artist.
///
/// # Errors
/// As [`add_artist`].
pub async fn add_imported_artist(
    pool: &PgPool,
    client: &MusicBrainzClient,
    foreign_artist_id: &str,
    choices: &ArtistAddChoices,
    place: ItemPlace,
) -> Result<i32, ArtistAddError> {
    store_artist(pool, client, foreign_artist_id, choices, None, place).await
}

/// `refresh` as a new artist's first `RefreshArtist`: the artist's id,
/// and its folder scanned whatever the settings.
#[must_use]
pub fn new_artist_refresh(mut refresh: NewCommand, artist_id: i32) -> NewCommand {
    refresh.body = json!({"artistIds": [artist_id], "isNewArtist": true});
    refresh
}

async fn store_artist(
    pool: &PgPool,
    client: &MusicBrainzClient,
    foreign_artist_id: &str,
    choices: &ArtistAddChoices,
    refresh: Option<NewCommand>,
    place: ItemPlace,
) -> Result<i32, ArtistAddError> {
    if music::artist_id_by_foreign(pool, foreign_artist_id)
        .await?
        .is_some()
    {
        return Err(ArtistAddError::Exists);
    }
    let artist = match client.artist(foreign_artist_id).await {
        Ok(artist) => map_artist(&artist),
        Err(MusicBrainzError::NotFound(_)) => return Err(ArtistAddError::NotFound),
        Err(error) => return Err(ArtistAddError::MusicBrainz(error)),
    };
    // MusicBrainz answers a merged id with the artist it went into.
    if artist.foreign_artist_id != foreign_artist_id
        && music::artist_id_by_foreign(pool, &artist.foreign_artist_id)
            .await?
            .is_some()
    {
        return Err(ArtistAddError::Exists);
    }
    let taken = artist_paths(pool).await?;
    let path = match &choices.folder {
        ArtistFolder::Path(path) => disk::clean_path(path),
        ArtistFolder::Root(root) => {
            let config = music::music_naming_config(pool).await?;
            let base = format!(
                "{}/{}",
                disk::clean_path(root),
                artist_folder(&config, &artist)
            );
            let built = unique_path(&base, &artist.disambiguation, &taken);
            let roots = all_root_paths(pool).await?;
            if let Some((code, message)) = artist_path_failure(&built, &roots, &taken, None) {
                return Err(ArtistAddError::Path(code, message, built));
            }
            built
        }
    };
    // Upstream: monitoring no albums adds the artist unmonitored.
    let monitor_none = choices.add_options.as_ref().is_some_and(|options| {
        MonitoringOptions::from_stored(options, foreign_artist_id)
            .monitor
            .as_deref()
            == Some("none")
    });
    let new = NewArtist {
        metadata: metadata_input(&artist),
        clean_name: clean_artist_name(&artist.name),
        sort_name: normalize_artist_title(&artist.name),
        path,
        monitored: choices.monitored && !monitor_none,
        monitor_new_items: choices.monitor_new_items.clone(),
        quality_profile_id: choices.quality_profile_id,
        metadata_profile_id: choices.metadata_profile_id,
        tags: choices.tags.clone(),
        add_options: choices.add_options.clone(),
    };
    let mut transaction = pool.begin().await?;
    let id = match music::insert_artist(&mut transaction, &new).await {
        Ok(id) => id,
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
            return Err(ArtistAddError::Exists);
        }
        Err(error) => return Err(error.into()),
    };
    if let Some(refresh) = refresh {
        commands::push_in(&mut transaction, &new_artist_refresh(refresh, id)).await?;
    }
    place.mark_added(&mut transaction, id).await?;
    transaction.commit().await?;
    tracing::info!(artist_id = id, name = %artist.name, "artist added");
    Ok(id)
}

/// What `POST /api/v1/album` asks for (Lidarr's `AlbumResource.ToModel`
/// as `AddAlbumService` reads it).
#[derive(Debug, Clone)]
pub struct AlbumAddChoices {
    pub monitored: bool,
    pub any_release_ok: bool,
    /// `addOptions.searchForNewAlbum`.
    pub search_for_new_album: bool,
    /// The artist to add when the library doesn't have the album's.
    pub artist: ArtistAddChoices,
}

/// Why an album wasn't added.
#[derive(Debug, thiserror::Error)]
pub enum AlbumAddError {
    #[error("This album has already been added.")]
    Exists,
    #[error("An album with this ID was not found")]
    NotFound,
    #[error("MusicBrainz lookup failed: {0}")]
    MusicBrainz(MusicBrainzError),
    /// Adding the album's artist failed.
    #[error(transparent)]
    Artist(ArtistAddError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Lidarr's `AddSkyhookData`: the album from MusicBrainz.
///
/// # Errors
/// Unknown to MusicBrainz, or MusicBrainz failing.
pub async fn lookup_album(
    client: &MusicBrainzClient,
    foreign_album_id: &str,
) -> Result<AlbumDetails, AlbumAddError> {
    match denkeeper_metadata::album_details(client, foreign_album_id).await {
        Ok(found) => Ok(found),
        Err(MusicBrainzError::NotFound(_)) => {
            tracing::error!(
                mbid = foreign_album_id,
                "Album with MusicBrainz Id {foreign_album_id} was not found, it may have been removed from Musicbrainz."
            );
            Err(AlbumAddError::NotFound)
        }
        Err(error) => Err(AlbumAddError::MusicBrainz(error)),
    }
}

/// The rest of Lidarr's `AddAlbum` once the artist is in the library:
/// exclusions of the album and its artist removed, the album stored
/// under `artist` with its releases, as added by hand, all in one
/// transaction. Its id.
///
/// # Errors
/// The database's.
pub async fn store_added_album(
    pool: &PgPool,
    found: &AlbumDetails,
    artist: &ArtistView,
    monitored: bool,
    any_release_ok: bool,
    search_for_new_album: bool,
) -> Result<i32, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let album_id = store_added_album_in(
        &mut transaction,
        found,
        artist,
        monitored,
        any_release_ok,
        search_for_new_album,
    )
    .await?;
    transaction.commit().await?;
    tracing::info!(album_id, title = %found.album.title, artist_id = artist.id, "album added");
    Ok(album_id)
}

/// [`store_added_album`] in the caller's transaction, so what the add
/// queues (the album's refresh) commits with it; the caller commits.
///
/// # Errors
/// The database's.
pub async fn store_added_album_in(
    connection: &mut PgConnection,
    found: &AlbumDetails,
    artist: &ArtistView,
    monitored: bool,
    any_release_ok: bool,
    search_for_new_album: bool,
) -> Result<i32, sqlx::Error> {
    music::unexclude_music(
        connection,
        &[
            found.album.foreign_album_id.clone(),
            found.artist.foreign_artist_id.clone(),
        ],
    )
    .await?;
    let album_id = denkeeper_metadata::write_album_details_in(
        connection,
        found,
        artist.artist_metadata_id,
        &artist.foreign_artist_id,
        monitored,
    )
    .await?;
    music::mark_album_added(
        connection,
        album_id,
        monitored,
        any_release_ok,
        search_for_new_album,
    )
    .await?;
    Ok(album_id)
}

/// Lidarr's `AddAlbumService.AddAlbum`: the album from MusicBrainz,
/// exclusions of it and its artist removed, its artist added when new
/// (`refresh_artist` queued for it, as [`add_artist`]), the album stored with
/// its releases as added by hand, then refreshed as Lidarr's
/// `AlbumAddedHandler` does: the artist when due (a new one always),
/// else the album. Lidarr stores the album without releases until that
/// refresh; here they come with it. The album's id.
///
/// # Errors
/// Already stored, unknown to MusicBrainz, MusicBrainz failing, the
/// artist's add failing, or the database's.
pub async fn add_album(
    pool: &PgPool,
    client: &MusicBrainzClient,
    foreign_album_id: &str,
    choices: &AlbumAddChoices,
    refresh_artist: NewCommand,
    mut refresh_album: NewCommand,
) -> Result<i32, AlbumAddError> {
    if music::album_id_by_foreign(pool, foreign_album_id)
        .await?
        .is_some()
    {
        return Err(AlbumAddError::Exists);
    }
    let found = lookup_album(client, foreign_album_id).await?;
    let artist_foreign = found.artist.foreign_artist_id.clone();
    let mut search = choices.search_for_new_album;
    let (artist_id, new_artist) = match music::artist_id_by_foreign(pool, &artist_foreign).await? {
        Some(id) => (id, false),
        None => {
            // Adding the artist and searching its missing albums: no search
            // for this one besides.
            if choices.artist.add_options.as_ref().is_some_and(|options| {
                MonitoringOptions::from_stored(options, &artist_foreign).search_for_missing_albums
            }) {
                search = false;
            }
            let id = add_artist(
                pool,
                client,
                &artist_foreign,
                &choices.artist,
                refresh_artist.clone(),
            )
            .await
            .map_err(AlbumAddError::Artist)?;
            (id, true)
        }
    };
    let artist = music::artist_views(pool, Some(artist_id))
        .await?
        .pop()
        .ok_or(AlbumAddError::Database(sqlx::Error::RowNotFound))?;
    // The album, its monitoring and its refresh (which searches it when
    // asked) in one transaction: a failure part way leaves no half-added
    // album.
    let mut transaction = pool.begin().await?;
    let album_id = store_added_album_in(
        &mut transaction,
        &found,
        &artist,
        choices.monitored,
        choices.any_release_ok,
        search,
    )
    .await?;
    if !new_artist {
        let queued = if should_refresh_artist(&artist, Utc::now()) {
            let mut queued = refresh_artist;
            queued.body = json!({"artistIds": [artist_id]});
            queued
        } else {
            refresh_album.body = json!({"albumId": album_id, "isNewAlbum": true});
            refresh_album
        };
        commands::push_in(&mut transaction, &queued).await?;
    }
    transaction.commit().await?;
    tracing::info!(album_id, title = %found.album.title, artist_id, "album added");
    Ok(album_id)
}

/// Lidarr's `ShouldRefreshArtist`: never refreshed; over 30 days ago;
/// not within 12 hours; continuing and over 2 days ago; or its newest
/// album out within 30 days.
#[must_use]
pub fn should_refresh_artist(artist: &ArtistView, now: chrono::DateTime<Utc>) -> bool {
    let Some(last) = artist.last_info_sync else {
        return true;
    };
    if last < now - chrono::TimeDelta::days(30) {
        return true;
    }
    if last >= now - chrono::TimeDelta::hours(12) {
        return false;
    }
    if artist.status != "ended" && last < now - chrono::TimeDelta::days(2) {
        return true;
    }
    artist
        .newest_album
        .is_some_and(|date| date > (now - chrono::TimeDelta::days(30)).date_naive())
}

/// Lidarr's `NewItemMonitorTypes`, by number.
pub(crate) const NEW_ITEM_MONITOR_TYPES: [&str; 3] = ["all", "none", "new"];

/// A Lidarr enum as its STJson converter reads one
/// (`JsonStringEnumConverter` with integer values allowed): a name in
/// any letter case, or the enum's number (its index in `names`) as a
/// JSON number or a string of digits. The name as `names` spells it;
/// `None` for anything else, a number outside the enum included (which
/// .NET would cast and keep).
pub(crate) fn lidarr_enum(value: &Value, names: &[&'static str]) -> Option<&'static str> {
    let number = match value {
        Value::Number(number) => number.as_u64()?,
        Value::String(text) => {
            let text = text.trim();
            match text.parse::<u64>() {
                Ok(number) => number,
                Err(_) => {
                    return names
                        .iter()
                        .copied()
                        .find(|name| name.eq_ignore_ascii_case(text));
                }
            }
        }
        _ => return None,
    };
    names.get(usize::try_from(number).ok()?).copied()
}

/// Lidarr's `MonitoringOptions` as stored in `add_options`, and as Album
/// Studio sends them.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct MonitoringOptions {
    pub(crate) monitor: Option<String>,
    albums_to_monitor: Vec<String>,
    /// `AddArtistOptions.SearchForMissingAlbums`.
    search_for_missing_albums: bool,
}

/// An `addOptions` body as Lidarr stores and answers it: its fields under
/// their own names (`monitor`, `albumsToMonitor`, `monitored`,
/// `searchForMissingAlbums`), whatever letter case they came in, and
/// `monitor` by name. Other fields are left out, as Lidarr's binding
/// drops them; a body that isn't an object is kept as sent.
pub(crate) fn normalized_add_options(sent: &Value) -> Value {
    const NAMES: [&str; 4] = [
        "monitor",
        "albumsToMonitor",
        "monitored",
        "searchForMissingAlbums",
    ];
    let Value::Object(fields) = sent else {
        return sent.clone();
    };
    let mut normalized = serde_json::Map::new();
    for (key, value) in fields {
        let Some(name) = NAMES.iter().find(|name| name.eq_ignore_ascii_case(key)) else {
            continue;
        };
        let value = if *name == "monitor" {
            lidarr_enum(value, &MONITOR_TYPES).map_or_else(|| value.clone(), Value::from)
        } else {
            value.clone()
        };
        normalized.insert((*name).to_owned(), value);
    }
    Value::Object(normalized)
}

/// Lidarr's `MonitorTypes`, by number.
const MONITOR_TYPES: [&str; 8] = [
    "all", "future", "missing", "existing", "latest", "first", "none", "unknown",
];

impl MonitoringOptions {
    /// An artist's stored `AddArtistOptions`, read field by field as
    /// Lidarr's STJson reads them: names in any letter case, `monitor` by
    /// name or number ([`lidarr_enum`]). A field that can't be read is
    /// logged and left at its default, so the others still apply.
    pub(crate) fn from_stored(stored: &Value, foreign_artist_id: &str) -> Self {
        let mut options = Self::default();
        let Value::Object(fields) = stored else {
            if !stored.is_null() {
                tracing::warn!(
                    foreign_artist_id,
                    options = %stored,
                    "artist add options aren't an object; ignored"
                );
            }
            return options;
        };
        for (key, value) in fields {
            let unread = if key.eq_ignore_ascii_case("monitor") {
                options.monitor = lidarr_enum(value, &MONITOR_TYPES).map(str::to_owned);
                options.monitor.is_none()
            } else if key.eq_ignore_ascii_case("albumsToMonitor") {
                match value {
                    Value::Array(items) => {
                        let ids: Vec<String> = items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect();
                        let all_read = ids.len() == items.len();
                        options.albums_to_monitor = ids;
                        !all_read
                    }
                    _ => true,
                }
            } else if key.eq_ignore_ascii_case("searchForMissingAlbums") {
                match value.as_bool() {
                    Some(search) => {
                        options.search_for_missing_albums = search;
                        false
                    }
                    None => true,
                }
            } else {
                false
            };
            if unread && !value.is_null() {
                tracing::warn!(
                    foreign_artist_id,
                    option = %key,
                    value = %value,
                    "artist add option not understood; ignored"
                );
            }
        }
        options
    }
}

/// Lidarr's `SetAlbumMonitoredStatus` over an artist's albums: the
/// albums named, or the `monitor` option, `with_files` naming the albums
/// with track files and a released album without them counting as
/// missing. The albums to monitor and to unmonitor; `None` leaves them
/// as they are.
fn monitoring_changes(
    options: &MonitoringOptions,
    albums: &[StoredAlbum],
    today: NaiveDate,
    with_files: &[i32],
) -> Option<(Vec<i32>, Vec<i32>)> {
    let ids = |pick: &dyn Fn(&StoredAlbum) -> bool| -> Vec<i32> {
        albums
            .iter()
            .filter(|album| pick(album))
            .map(|album| album.id)
            .collect()
    };
    if !options.albums_to_monitor.is_empty() {
        let named =
            |album: &StoredAlbum| options.albums_to_monitor.contains(&album.foreign_album_id);
        return Some((ids(&named), ids(&|album| !named(album))));
    }
    let has_files = |album: &StoredAlbum| with_files.contains(&album.id);
    let missing = |album: &StoredAlbum| {
        !has_files(album) && album.release_date.is_some_and(|date| date <= today)
    };
    // .NET orders a missing date first.
    let first = albums
        .iter()
        .min_by_key(|album| album.release_date)
        .map(|album| album.id);
    let latest = albums
        .iter()
        .rev()
        .max_by_key(|album| album.release_date)
        .map(|album| album.id);
    let only = |chosen: Option<i32>| {
        Some((
            chosen.into_iter().collect(),
            ids(&|album| Some(album.id) != chosen),
        ))
    };
    match options
        .monitor
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("all") => Some((ids(&|_| true), Vec::new())),
        Some("future") => Some((Vec::new(), ids(&|album| has_files(album) || missing(album)))),
        Some("missing") => Some((ids(&missing), ids(&has_files))),
        Some("existing") => Some((ids(&has_files), ids(&missing))),
        Some("latest") => only(latest),
        Some("first") => only(first),
        Some("none") => Some((Vec::new(), ids(&|_| true))),
        _ => None,
    }
}

/// Lidarr's `SetAlbumMonitoredStatus` for Album Studio: the albums'
/// monitoring by `options`, then the artist's `monitored` and
/// `monitor_new_items`. With no options only the artist changes; with an
/// unknown `monitor` and no albums named nothing does, as in Lidarr
/// (which returns before saving the artist).
///
/// # Errors
/// The database's.
pub(crate) async fn set_album_monitored_status(
    pool: &PgPool,
    artist: &ArtistView,
    options: Option<&MonitoringOptions>,
    monitored: bool,
    monitor_new_items: &str,
) -> Result<(), sqlx::Error> {
    if let Some(options) = options {
        let albums = music::artist_albums(pool, artist.artist_metadata_id).await?;
        let with_files = albums_with_files(pool, artist.id).await?;
        let Some((monitor, unmonitor)) =
            monitoring_changes(options, &albums, Utc::now().date_naive(), &with_files)
        else {
            return Ok(());
        };
        music::set_albums_monitored(pool, &monitor, true).await?;
        music::set_albums_monitored(pool, &unmonitor, false).await?;
    }
    let mut transaction = pool.begin().await?;
    music::update_artist(
        &mut transaction,
        artist.id,
        &music::ArtistEdit {
            path: artist.path.clone(),
            monitored,
            monitor_new_items: monitor_new_items.to_owned(),
            quality_profile_id: artist.quality_profile_id,
            metadata_profile_id: artist.metadata_profile_id,
            tags: artist.tags.clone(),
        },
    )
    .await?;
    transaction.commit().await
}

/// The ids of the artist's albums with track files, once each.
async fn albums_with_files(pool: &PgPool, artist_id: i32) -> Result<Vec<i32>, sqlx::Error> {
    let mut with_files: Vec<i32> =
        music::track_files(pool, &music::TrackFileSelection::Artist(artist_id))
            .await?
            .into_iter()
            .filter_map(|file| file.album_id)
            .collect();
    with_files.sort_unstable();
    with_files.dedup();
    Ok(with_files)
}

/// The first scan of a new artist's folder, before its add is finished
/// (Lidarr's `RescanArtists` for a new artist, whose `ArtistScannedEvent`
/// finishes the add): the files already there are recorded, so the add
/// options see which albums have them. Holds the disk lock, as the
/// `RescanFolders` command would (D182). A failed scan is logged and the
/// add finished anyway, with the files as recorded (Lidarr's
/// `ArtistScanSkippedEvent`).
async fn scan_new_artist(pool: &PgPool, folders: &Folders, artist: &ArtistView) {
    let arguments = RescanFoldersArguments {
        folders: Some(vec![artist.path.clone()]),
        filter: FilterFiles::Matched,
        artist_ids: Some(vec![artist.id]),
    };
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    if let Err(error) = crate::music_import::music_disk_scan::scan(pool, folders, &arguments).await
    {
        tracing::warn!(artist_id = artist.id, %error, "new artist's folder not scanned");
    }
}

/// Lidarr's `ArtistScannedHandler` for an artist just added, once its
/// first refresh and the scan of its folder are done: the albums
/// monitored as its add options choose (`AlbumMonitoredService`, with the
/// albums the scan found files for), connections' `ArtistAdd` notice
/// (`ArtistAddCompletedEvent`), with `searchForMissingAlbums` a
/// `MissingAlbumSearch` for the artist, and the options cleared. All in
/// one transaction, so a crash or a second refresh can neither apply the
/// options again nor tell or search twice; nothing when another refresh
/// finished the add first.
async fn finish_artist_add(pool: &PgPool, artist: &ArtistView) -> Result<(), sqlx::Error> {
    let Some(stored) = &artist.add_options else {
        return Ok(());
    };
    let options = MonitoringOptions::from_stored(stored, &artist.foreign_artist_id);
    let albums = music::artist_albums(pool, artist.artist_metadata_id).await?;
    let with_files = albums_with_files(pool, artist.id).await?;
    let mut transaction = pool.begin().await?;
    if !music::clear_artist_add_options(&mut transaction, artist.id).await? {
        return Ok(());
    }
    if let Some((monitor, unmonitor)) =
        monitoring_changes(&options, &albums, Utc::now().date_naive(), &with_files)
    {
        music::set_albums_monitored(&mut *transaction, &monitor, true).await?;
        music::set_albums_monitored(&mut *transaction, &unmonitor, false).await?;
    }
    let notice = crate::notifications::notice_builder::artist_notice(
        &mut transaction,
        denkeeper_notifications::Event::ArtistAdd,
        artist.id,
        &[],
    )
    .await?;
    crate::notifications::notice_builder::queue(&mut transaction, &notice).await?;
    if options.search_for_missing_albums {
        commands::push_in(
            &mut transaction,
            &crate::command_queue::queued(
                command_names::MISSING_ALBUM_SEARCH,
                serde_json::json!({"artistId": artist.id}),
            ),
        )
        .await?;
    }
    transaction.commit().await?;
    tracing::info!(
        artist_id = artist.id,
        artist = %artist.name,
        "performed the post-add actions of a recently added artist"
    );
    Ok(())
}

/// Lidarr's `AlbumDeletedEvent` for the albums a refresh removes, queued
/// in the refresh's transaction while they are still there: an
/// `AlbumDelete` notice each. `deletedFiles` is true, as Lidarr's
/// `RefreshAlbumService.DeleteEntity` removes them with
/// `DeleteAlbum(id, true)` (such albums have no files).
#[derive(Debug, Clone, Copy, Default)]
pub struct AlbumDeleteNotices;

impl denkeeper_metadata::RemovedAlbums for AlbumDeleteNotices {
    async fn removing(
        &self,
        connection: &mut PgConnection,
        artist_id: i32,
        album_ids: &[i32],
    ) -> Result<(), sqlx::Error> {
        for album_id in album_ids {
            let mut notice = crate::notifications::notice_builder::artist_notice(
                connection,
                denkeeper_notifications::Event::AlbumDelete,
                artist_id,
                std::slice::from_ref(album_id),
            )
            .await?;
            if notice.albums.is_empty() {
                continue;
            }
            notice.deleted_files = true;
            crate::notifications::notice_builder::queue(connection, &notice).await?;
        }
        Ok(())
    }
}

/// `RefreshArtistCommand`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshArtistArguments {
    #[serde(default)]
    artist_ids: Vec<i32>,
    /// Lidarr's older single `artistId`.
    #[serde(default)]
    artist_id: Option<i32>,
    /// The artist was just added: its folder is scanned whatever the
    /// settings.
    #[serde(default)]
    is_new_artist: bool,
}

/// Lidarr's `RescanArtists`: the filter of the scan that follows a
/// refresh, `None` for no scan. `setting` is "Rescan Artist Folder after
/// Refresh"; `updated` whether the refresh changed anything.
fn rescan_after_refresh(
    setting: &str,
    is_new: bool,
    manual: bool,
    updated: bool,
) -> Option<FilterFiles> {
    if is_new {
        Some(FilterFiles::Matched)
    } else if setting == "never" || (setting == "afterManual" && !manual) || (!updated && !manual) {
        None
    } else if updated {
        Some(FilterFiles::Matched)
    } else {
        Some(FilterFiles::Known)
    }
}

/// Queues the scan after a refresh of `artists`: a new artist's folder,
/// else every music root folder.
async fn queue_refresh_rescan(
    pool: &PgPool,
    artists: &[&ArtistView],
    is_new: bool,
    manual: bool,
    updated: bool,
) -> Result<(), sqlx::Error> {
    let setting = crate::media_settings::media_management(pool)
        .await?
        .rescan_after_refresh;
    let Some(filter) = rescan_after_refresh(&setting, is_new, manual, updated) else {
        tracing::debug!(is_new, manual, updated, "no rescan after the refresh");
        return Ok(());
    };
    let folders: Vec<String> = artists.iter().map(|artist| artist.path.clone()).collect();
    let ids: Vec<i32> = artists.iter().map(|artist| artist.id).collect();
    let mut connection = pool.acquire().await?;
    queue_rescan(
        &mut connection,
        is_new.then_some(folders.as_slice()),
        filter,
        false,
        Some(&ids),
    )
    .await
}

const NO_MUSICBRAINZ: &str = "MusicBrainz client not set up; artists can't be refreshed";

/// Refreshes the artists named, or every artist: all for a user's
/// refresh, those `ShouldRefreshArtist` picks for a scheduled one. One
/// failing doesn't stop the others; the command fails at the end naming
/// them. Their images are kept in `folders`.
async fn refresh_artists(
    pool: &PgPool,
    folders: &Folders,
    client: Option<&MusicBrainzClient>,
    covers: Option<&CoverArtClient>,
    command: &Command,
) -> HandlerResult {
    let Some(client) = client else {
        return Err(CommandError::new(NO_MUSICBRAINZ.to_owned()));
    };
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RefreshArtistArguments>(command.body.clone())
            .map_err(|error| {
                CommandError::new(format!("Invalid RefreshArtist arguments: {error}"))
            })?;
    let mut ids = arguments.artist_ids;
    ids.extend(arguments.artist_id.filter(|id| *id > 0));
    let selected = !ids.is_empty();
    let artists = music::artist_views(pool, None)
        .await
        .map_err(|error| CommandError::new(format!("Could not list artists: {error}")))?;
    if ids.is_empty() {
        let now = Utc::now();
        ids = artists
            .iter()
            .filter(|artist| {
                command.trigger == commands::Trigger::Manual || should_refresh_artist(artist, now)
            })
            .map(|artist| artist.id)
            .collect();
    }
    let mut failures = Vec::new();
    // Lidarr's `infoUpdated`; here albums added or removed (the refresh
    // doesn't tell a changed album from an unchanged one).
    let mut updated = false;
    // New artists whose folders were scanned before their adds finished.
    let mut scanned_now = Vec::new();
    for id in &ids {
        let outcome =
            denkeeper_metadata::refresh_artist(pool, client, *id, &AlbumDeleteNotices).await;
        let added = match outcome {
            Ok(report) if report.removed => continue,
            Ok(report) => {
                updated |= report.albums_added > 0 || report.albums_removed > 0;
                report.added
            }
            Err(error) => {
                tracing::warn!(artist_id = id, %error, "artist refresh failed");
                failures.push(format!("artist {id}: {error}"));
                continue;
            }
        };
        let refreshed = music::artist_views(pool, Some(*id)).await;
        if let Ok(Some(artist)) = refreshed.map(|mut found| found.pop()) {
            // Lidarr's `ArtistScannedHandler`, after the scan: an artist
            // just added has its folder scanned now and then its add
            // options applied, any other its new albums searched.
            let past_add = artist.add_options.is_none();
            if !past_add {
                scan_new_artist(pool, folders, &artist).await;
                scanned_now.push(artist.id);
            }
            if let Err(error) = finish_artist_add(pool, &artist).await {
                tracing::warn!(artist_id = id, %error, "add options not applied");
            }
            if let Err(error) =
                search_after_refresh(pool, &artist, past_add.then_some(added.as_slice())).await
            {
                tracing::warn!(artist_id = id, %error, "new albums not searched");
            }
            // Lidarr's `UpdateTags`.
            if let Err(error) =
                crate::auto_tagging::apply::apply_artist_auto_tags(pool, &[*id]).await
            {
                tracing::warn!(artist_id = id, %error, "auto tags not applied");
            }
            // A local artist (D198) has nothing on fanart.tv or the Cover
            // Art Archive: its covers are its folders' own.
            if let Some(covers) = covers.filter(|_| !music::is_local_id(&artist.foreign_artist_id))
            {
                let written =
                    music_covers::ensure_artist_covers(covers, pool, folders.covers(), &artist)
                        .await;
                // Lidarr's `MediaCoversUpdatedEvent`.
                if written > 0
                    && let Err(error) = crate::metadata_files::music_writer::write_artist_images(
                        pool, folders, artist.id,
                    )
                    .await
                {
                    tracing::warn!(artist_id = id, %error, "artist images not written");
                }
            }
            // Lidarr's `SyncTags`, under "sync" only; not beside an
            // import, move or rename (D182).
            let disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
            let synced = crate::music_import::track_retag::sync_tags(
                pool,
                folders,
                &music::TrackFileSelection::Artist(*id),
            )
            .await;
            drop(disk);
            if let Err(error) = synced {
                tracing::warn!(artist_id = id, %error, "tags not synced");
            }
        }
    }
    // The folders are kept by the cover client's refreshes: without
    // one (a client that couldn't be set up, tests) none are written and
    // none removed.
    if !ids.is_empty() && covers.is_some() {
        music_covers::remove_gone_covers(pool, folders.covers()).await;
    }
    // Every artist named, refreshed or not; all of them for a refresh
    // of all. A new artist's folder scanned already isn't again.
    let scanned: Vec<&ArtistView> = artists
        .iter()
        .filter(|artist| !selected || ids.contains(&artist.id))
        .filter(|artist| !(arguments.is_new_artist && scanned_now.contains(&artist.id)))
        .collect();
    let manual = command.trigger == commands::Trigger::Manual;
    if arguments.is_new_artist && scanned.is_empty() {
        tracing::debug!("the new artists' folders were scanned with their refresh");
    } else if let Err(error) =
        queue_refresh_rescan(pool, &scanned, arguments.is_new_artist, manual, updated).await
    {
        tracing::warn!(%error, "rescan after the refresh not queued");
    }
    if failures.is_empty() {
        Ok(Some(format!("Refreshed {} artists", ids.len())))
    } else {
        Err(CommandError::new(format!(
            "Refresh failed for {}",
            failures.join("; ")
        )))
    }
}

/// Lidarr's `AlbumRefreshedService.Search`: the artist's albums flagged
/// to be searched once added (flags cleared) and, given the albums a
/// refresh added (`AlbumInfoRefreshedEvent`, an artist past its add), the
/// monitored ones out in the last 180 days or by tomorrow when the
/// artist is monitored, searched in one `AlbumSearch`.
async fn search_after_refresh(
    pool: &PgPool,
    artist: &ArtistView,
    added: Option<&[AddedAlbum]>,
) -> Result<(), sqlx::Error> {
    let mut ids = music::take_albums_to_search(pool, artist.artist_metadata_id).await?;
    if let Some(added) = added
        && artist.monitored
    {
        let today = Utc::now().date_naive();
        let (from, to) = (today - Days::new(180), today + Days::new(1));
        ids.extend(
            added
                .iter()
                .filter(|album| {
                    album.monitored
                        && album
                            .release_date
                            .is_some_and(|date| (from..=to).contains(&date))
                })
                .map(|album| album.id),
        );
    }
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }
    tracing::info!(
        artist_id = artist.id,
        albums = ids.len(),
        "searching for albums added during the refresh"
    );
    commands::push(
        pool,
        &crate::command_queue::queued(command_names::ALBUM_SEARCH, json!({"albumIds": ids})),
    )
    .await?;
    Ok(())
}

/// `RefreshAlbumCommand`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshAlbumArguments {
    #[serde(default)]
    album_id: Option<i32>,
    /// The album was just added: its artist's folder is scanned.
    #[serde(default)]
    is_new_album: bool,
}

/// Lidarr's `RefreshAlbumService.Execute`: one album refreshed (nothing
/// without an id), its artist's flagged albums searched, and a new
/// album's artist folder scanned for matched files. Lidarr searches
/// after that scan; here after the refresh, as artists' adds are
/// finished (D177).
async fn refresh_one_album(
    pool: &PgPool,
    folders: &Folders,
    client: Option<&MusicBrainzClient>,
    covers: Option<&CoverArtClient>,
    command: &Command,
) -> HandlerResult {
    let Some(client) = client else {
        return Err(CommandError::new(NO_MUSICBRAINZ.to_owned()));
    };
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RefreshAlbumArguments>(command.body.clone())
            .map_err(|error| {
                CommandError::new(format!("Invalid RefreshAlbum arguments: {error}"))
            })?;
    let Some(album_id) = arguments.album_id else {
        return Ok(None);
    };
    let outcome = denkeeper_metadata::refresh_album(pool, client, album_id, &AlbumDeleteNotices)
        .await
        .map_err(|error| {
            CommandError::new(format!("Refresh failed for album {album_id}: {error}"))
        })?;
    if outcome == AlbumRefreshOutcome::Deleted {
        return Ok(None);
    }
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let Some(album) = music::album_for_refresh(pool, album_id)
        .await
        .map_err(database)?
    else {
        return Ok(None);
    };
    let Some(artist_id) = album.artist_id else {
        return Ok(None);
    };
    if let Some(artist) = music::artist_views(pool, Some(artist_id))
        .await
        .map_err(database)?
        .pop()
    {
        if let Err(error) = search_after_refresh(pool, &artist, None).await {
            tracing::warn!(album_id, %error, "flagged albums not searched");
        }
        if let Some(covers) = covers.filter(|_| outcome != AlbumRefreshOutcome::Local) {
            music_covers::ensure_artist_covers(covers, pool, folders.covers(), &artist).await;
        }
        let disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
        let synced = crate::music_import::track_retag::sync_tags(
            pool,
            folders,
            &music::TrackFileSelection::Albums(vec![album_id]),
        )
        .await;
        drop(disk);
        if let Err(error) = synced {
            tracing::warn!(album_id, %error, "tags not synced");
        }
        if arguments.is_new_album {
            let folders = [artist.path.clone()];
            let mut connection = pool.acquire().await.map_err(database)?;
            queue_rescan(
                &mut connection,
                Some(&folders),
                FilterFiles::Matched,
                false,
                None,
            )
            .await
            .map_err(database)?;
        }
    }
    Ok(None)
}

/// Registers `RefreshArtist`, a long-running command as Lidarr's, and
/// `RefreshAlbum`.
///
/// `covers` fetches artist and album images after each refresh, kept in
/// `folders`; none keeps no images.
pub fn register(
    registry: &mut Registry,
    pool: PgPool,
    client: Option<Arc<MusicBrainzClient>>,
    covers: Option<Arc<CoverArtClient>>,
    folders: Folders,
) {
    let flags = commands::CommandFlags {
        is_long_running: true,
        ..commands::CommandFlags::default()
    };
    let (album_pool, album_client, album_covers, album_folders) = (
        pool.clone(),
        client.clone(),
        covers.clone(),
        folders.clone(),
    );
    registry.register(command_names::REFRESH_ARTIST, flags, move |command| {
        let pool = pool.clone();
        let client = client.clone();
        let covers = covers.clone();
        let folders = folders.clone();
        async move {
            refresh_artists(
                &pool,
                &folders,
                client.as_deref(),
                covers.as_deref(),
                &command,
            )
            .await
        }
    });
    registry.register(
        command_names::REFRESH_ALBUM,
        commands::CommandFlags::default(),
        move |command| {
            let pool = album_pool.clone();
            let client = album_client.clone();
            let covers = album_covers.clone();
            let folders = album_folders.clone();
            async move {
                refresh_one_album(
                    &pool,
                    &folders,
                    client.as_deref(),
                    covers.as_deref(),
                    &command,
                )
                .await
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_options_are_answered_under_lidarrs_names() {
        assert_eq!(
            normalized_add_options(
                &json!({"Monitor": 4, "SEARCHFORMISSINGALBUMS": true, "other": 1})
            ),
            json!({"monitor": "latest", "searchForMissingAlbums": true}),
            "names in their case, the monitor type by name, unknown fields dropped"
        );
        assert_eq!(
            normalized_add_options(&json!({"monitor": "future", "albumsToMonitor": ["a1"]})),
            json!({"monitor": "future", "albumsToMonitor": ["a1"]}),
            "Lidarr's own form is kept"
        );
    }

    #[test]
    fn lidarr_enums_read_by_name_or_number() {
        let names = &NEW_ITEM_MONITOR_TYPES;
        assert_eq!(lidarr_enum(&json!("NEW"), names), Some("new"), "any case");
        assert_eq!(lidarr_enum(&json!(1), names), Some("none"), "by number");
        assert_eq!(lidarr_enum(&json!("2"), names), Some("new"), "digits");
        assert_eq!(lidarr_enum(&json!("sometimes"), names), None, "unknown");
        assert_eq!(lidarr_enum(&json!(3), names), None, "past the enum");
        assert_eq!(lidarr_enum(&json!(-1), names), None, "negative");
        assert_eq!(lidarr_enum(&json!(true), names), None, "not a name");
    }

    #[test]
    fn stored_add_options_are_read_field_by_field() {
        let pascal = MonitoringOptions::from_stored(
            &json!({"Monitor": "Latest", "SearchForMissingAlbums": true}),
            "a",
        );
        assert_eq!(pascal.monitor.as_deref(), Some("latest"), "any case");
        assert!(pascal.search_for_missing_albums, "PascalCase name read");
        let number = MonitoringOptions::from_stored(&json!({"monitor": 6}), "a");
        assert_eq!(number.monitor.as_deref(), Some("none"), "6 is None");
        let partly = MonitoringOptions::from_stored(
            &json!({"monitor": "sometimes", "albumsToMonitor": ["x", 3],
                    "searchForMissingAlbums": true}),
            "a",
        );
        assert_eq!(partly.monitor, None, "an unknown monitor is dropped");
        assert_eq!(
            partly.albums_to_monitor,
            vec!["x".to_owned()],
            "the ids that are text"
        );
        assert!(
            partly.search_for_missing_albums,
            "a bad field doesn't spoil the others"
        );
        let other = MonitoringOptions::from_stored(&json!("all"), "a");
        assert_eq!(other.monitor, None, "not an object");
    }

    #[test]
    fn a_refresh_is_followed_by_lidarrs_rescan() {
        let new = rescan_after_refresh("never", true, false, false);
        assert_eq!(new, Some(FilterFiles::Matched), "a new artist always");
        assert_eq!(rescan_after_refresh("never", false, true, true), None);
        assert_eq!(
            rescan_after_refresh("afterManual", false, false, true),
            None
        );
        assert_eq!(rescan_after_refresh("always", false, false, false), None);
        assert_eq!(
            rescan_after_refresh("always", false, true, false),
            Some(FilterFiles::Known)
        );
        assert_eq!(
            rescan_after_refresh("afterManual", false, true, true),
            Some(FilterFiles::Matched)
        );
        assert_eq!(
            rescan_after_refresh("always", false, false, true),
            Some(FilterFiles::Matched)
        );
    }

    fn album(id: i32, date: Option<&str>) -> StoredAlbum {
        StoredAlbum {
            id,
            foreign_album_id: format!("a{id}"),
            monitored: true,
            release_date: date.map(|text| text.parse().unwrap()),
        }
    }

    #[test]
    fn add_options_monitor_as_lidarrs() {
        let today: NaiveDate = "2026-12-21".parse().unwrap();
        let albums = [
            album(1, Some("2001-01-01")),
            album(2, None),
            album(3, Some("2030-01-01")),
            album(4, Some("2020-01-01")),
        ];
        let with = |monitor: &str| MonitoringOptions {
            monitor: Some(monitor.to_owned()),
            ..MonitoringOptions::default()
        };
        let changes =
            |options: &MonitoringOptions| monitoring_changes(options, &albums, today, &[]);
        assert_eq!(changes(&with("all")), Some((vec![1, 2, 3, 4], vec![])));
        assert_eq!(changes(&with("future")), Some((vec![], vec![1, 4])));
        assert_eq!(changes(&with("missing")), Some((vec![1, 4], vec![])));
        assert_eq!(changes(&with("latest")), Some((vec![3], vec![1, 2, 4])));
        assert_eq!(
            changes(&with("first")),
            Some((vec![2], vec![1, 3, 4])),
            "an undated album sorts first"
        );
        assert_eq!(changes(&with("unknown")), None);
        let named = MonitoringOptions {
            monitor: Some("none".to_owned()),
            albums_to_monitor: vec!["a4".to_owned()],
            search_for_missing_albums: true,
        };
        assert_eq!(changes(&named), Some((vec![4], vec![1, 2, 3])));
        // Album Studio: album 4 has files.
        let studio =
            |options: &MonitoringOptions| monitoring_changes(options, &albums, today, &[4]);
        assert_eq!(studio(&with("future")), Some((vec![], vec![1, 4])));
        assert_eq!(studio(&with("missing")), Some((vec![1], vec![4])));
        assert_eq!(studio(&with("existing")), Some((vec![4], vec![1])));
    }

    fn artist(days_ago: Option<i64>, status: &str, newest: Option<&str>) -> ArtistView {
        let now = now();
        ArtistView {
            id: 1,
            artist_metadata_id: 1,
            foreign_artist_id: String::new(),
            name: String::new(),
            disambiguation: String::new(),
            artist_type: None,
            status: status.to_owned(),
            genres: Vec::new(),
            links: Value::Null,
            images: Value::Null,
            rating: None,
            rating_votes: 0,
            clean_name: String::new(),
            sort_name: String::new(),
            metadata_sort_name: String::new(),
            path: String::new(),
            monitored: true,
            monitor_new_items: "all".to_owned(),
            quality_profile_id: 1,
            metadata_profile_id: 1,
            added: now,
            last_info_sync: days_ago.map(|days| now - chrono::TimeDelta::days(days)),
            add_options: None,
            tags: Vec::new(),
            album_count: 0,
            track_count: 0,
            total_track_count: 0,
            track_file_count: 0,
            size_on_disk: 0,
            newest_album: newest.map(|text| text.parse().unwrap()),
        }
    }

    fn now() -> chrono::DateTime<Utc> {
        "2026-12-21T12:00:00Z".parse().unwrap()
    }

    #[test]
    fn artists_refresh_by_lidarrs_rules() {
        let now = now();
        assert!(
            should_refresh_artist(&artist(None, "ended", None), now),
            "an artist never refreshed is refreshed"
        );
        assert!(
            should_refresh_artist(&artist(Some(31), "ended", None), now),
            "an artist refreshed over 30 days ago is refreshed"
        );
        assert!(
            !should_refresh_artist(&artist(Some(0), "continuing", None), now),
            "an artist refreshed within 12 hours waits"
        );
        assert!(
            should_refresh_artist(&artist(Some(3), "continuing", None), now),
            "a continuing artist refreshed over 2 days ago is refreshed"
        );
        assert!(
            !should_refresh_artist(&artist(Some(1), "continuing", None), now),
            "a continuing artist refreshed a day ago waits"
        );
        assert!(
            !should_refresh_artist(&artist(Some(10), "ended", Some("2020-01-01")), now),
            "an ended artist refreshed 10 days ago, with no recent album, waits"
        );
        assert!(
            should_refresh_artist(&artist(Some(10), "ended", Some("2026-12-10")), now),
            "an album out within 30 days makes the artist refresh"
        );
    }

    #[test]
    fn taken_paths_get_the_disambiguation_then_a_number() {
        let taken = [
            (1, "/music/Band".to_owned()),
            (2, "/music/Band (UK)".to_owned()),
        ];
        assert_eq!(unique_path("/music/Other", "UK", &taken), "/music/Other");
        assert_eq!(unique_path("/music/Band", "", &taken), "/music/Band (1)");
        assert_eq!(
            unique_path("/music/Band", "UK", &taken),
            "/music/Band (UK) (1)"
        );
        assert_eq!(unique_path("/music/Band", "US", &taken), "/music/Band (US)");
    }
}
