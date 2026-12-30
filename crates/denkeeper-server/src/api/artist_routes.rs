//! Lidarr's `/api/v1/artist` (D177): artists listed, read, looked up on
//! MusicBrainz, added with Lidarr's `ArtistController` rules, edited and
//! deleted. Ported from Lidarr's `ArtistController`,
//! `ArtistLookupController` and `ArtistResource` (GPLv3, Copyright Team
//! Lidarr).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::SecondsFormat;
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Priority, Trigger};
use denkeeper_db::library;
use denkeeper_db::music::{self, AlbumSelection, AlbumView, ArtistEdit, ArtistView};
use denkeeper_db::sqlx::PgConnection;
use denkeeper_metadata::musicbrainz::mb_client::{MusicBrainzClient, MusicBrainzError};
use denkeeper_metadata::{MusicArtist, search_artists};
use denkeeper_organizer::track_file_name_builder::{self, MusicNamingConfig, NamingArtist};
use denkeeper_parser::music_title::{clean_artist_name, normalize_artist_title};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::album_routes::album_resource;
use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::query::Query;
use crate::api::series_add::{Failures, blank, text_value};
use crate::music_artists::{
    self, ArtistAddChoices, ArtistAddError, ArtistFolder, all_root_paths, artist_folder,
    artist_path_failure, artist_paths,
};
use crate::{disk, music_covers, naming};

/// The fields of an `ArtistResource` body that are read.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct ArtistRequest {
    pub(crate) artist_name: Option<String>,
    pub(crate) foreign_artist_id: Option<String>,
    pub(crate) path: Option<String>,
    pub(crate) root_folder_path: Option<String>,
    pub(crate) quality_profile_id: Option<i32>,
    pub(crate) metadata_profile_id: Option<i32>,
    pub(crate) monitored: Option<bool>,
    pub(crate) monitor_new_items: Option<MonitorNewItems>,
    pub(crate) tags: Option<Vec<i32>>,
    pub(crate) add_options: Option<Value>,
}

/// Lidarr's `NewItemMonitorTypes` in a request body, read as
/// [`music_artists::lidarr_enum`] reads it. Anything else fails the
/// body's read: a 400, as Lidarr's model binding answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MonitorNewItems(&'static str);

impl MonitorNewItems {
    /// The value as stored: `all`, `none` or `new`.
    pub(crate) fn name(self) -> &'static str {
        self.0
    }
}

impl<'de> Deserialize<'de> for MonitorNewItems {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        music_artists::lidarr_enum(&value, &music_artists::NEW_ITEM_MONITOR_TYPES)
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown monitorNewItems {value}")))
    }
}

pub(crate) fn musicbrainz(api: &ApiState) -> Result<&MusicBrainzClient, ApiError> {
    api.musicbrainz
        .as_deref()
        .ok_or_else(|| ApiError::Unavailable("MusicBrainz client not set up".to_owned()))
}

pub(crate) fn timestamp(time: chrono::DateTime<chrono::Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Lidarr's `GetBestRootFolderPath`: the music root folder holding the
/// path, the longest when nested, else the path's parent.
fn root_folder_path(path: &str, roots: &[String]) -> String {
    roots
        .iter()
        .filter(|root| disk::is_parent_path(root, path))
        .max_by_key(|root| root.len())
        .cloned()
        .unwrap_or_else(|| {
            path.rsplit_once('/')
                .map_or_else(String::new, |(parent, _)| parent.to_owned())
        })
}

fn ratings(rating: Option<f32>, votes: i32) -> Value {
    json!({"votes": votes, "value": rating.unwrap_or(0.0)})
}

/// Where image resources point: the URL base and the folder images are
/// kept in.
pub(crate) struct Covers {
    url_base: Arc<str>,
    root: PathBuf,
}

impl Covers {
    pub(crate) fn of(api: &ApiState) -> Self {
        Self {
            url_base: api.url_base.clone(),
            root: api.folders.covers().to_path_buf(),
        }
    }

    /// An artist's images with the local copies' `url`s.
    pub(crate) fn artist_images(&self, images: &Value, artist_id: i32) -> Value {
        let mut images = images.clone();
        music_covers::add_local_urls(
            &mut images,
            &format!("{}/MediaCover/Artists", self.url_base),
            &music_covers::artist_root(&self.root),
            artist_id,
        );
        images
    }

    /// An album's images with the local copies' `url`s.
    pub(crate) fn album_images(&self, images: &Value, album_id: i32) -> Value {
        let mut images = images.clone();
        music_covers::add_local_urls(
            &mut images,
            &format!("{}/MediaCover/Albums", self.url_base),
            &music_covers::album_root(&self.root),
            album_id,
        );
        images
    }
}

/// What artist resources read beside the artist: the music root
/// folders and each artist's next and last albums.
pub(crate) struct ArtistContext {
    pub(crate) covers: Covers,
    /// For a found artist's folder.
    naming: MusicNamingConfig,
    roots: Vec<String>,
    next: HashMap<i32, AlbumView>,
    last: HashMap<i32, AlbumView>,
}

impl ArtistContext {
    pub(crate) async fn load(api: &ApiState) -> Result<Self, ApiError> {
        Self::load_of(api, None).await
    }

    /// As [`Self::load`], with only `artists`' next and last albums when
    /// given: one artist's page needn't read every artist's (D181).
    pub(crate) async fn load_for(api: &ApiState, artists: &[i32]) -> Result<Self, ApiError> {
        Self::load_of(api, Some(artists)).await
    }

    async fn load_of(api: &ApiState, artists: Option<&[i32]>) -> Result<Self, ApiError> {
        let roots = music_roots(api).await?;
        let picks = if artists.is_some_and(<[i32]>::is_empty) {
            Vec::new()
        } else {
            music::next_and_last_albums(&api.pool, artists).await?
        };
        let ids: Vec<i32> = picks
            .iter()
            .flat_map(|pick| [pick.next, pick.last])
            .flatten()
            .collect();
        let albums = if ids.is_empty() {
            Vec::new()
        } else {
            music::album_views(
                &api.pool,
                &AlbumSelection {
                    album_ids: Some(ids),
                    ..AlbumSelection::default()
                },
            )
            .await?
        };
        let albums: HashMap<i32, &AlbumView> =
            albums.iter().map(|album| (album.id, album)).collect();
        let find =
            |id: Option<i32>| id.and_then(|id| albums.get(&id).map(|album| (*album).clone()));
        let mut next = HashMap::new();
        let mut last = HashMap::new();
        for pick in &picks {
            if let Some(album) = find(pick.next) {
                next.insert(pick.artist_id, album);
            }
            if let Some(album) = find(pick.last) {
                last.insert(pick.artist_id, album);
            }
        }
        Ok(Self {
            covers: Covers::of(api),
            naming: music::music_naming_config(&api.pool).await?,
            roots,
            next,
            last,
        })
    }
}

/// A library artist as Lidarr's `ArtistResource`; null fields left out.
pub(crate) fn resource(artist: &ArtistView, context: &ArtistContext) -> Value {
    let roots = &context.roots;
    let mut resource = json!({
        "id": artist.id,
        "status": artist.status,
        "ended": artist.status == "ended",
        "artistName": artist.name,
        "foreignArtistId": artist.foreign_artist_id,
        "tadbId": 0,
        "discogsId": 0,
        "disambiguation": artist.disambiguation,
        "links": artist.links,
        "images": context.covers.artist_images(&artist.images, artist.id),
        "members": [],
        "path": artist.path,
        "qualityProfileId": artist.quality_profile_id,
        "metadataProfileId": artist.metadata_profile_id,
        "monitored": artist.monitored,
        "monitorNewItems": artist.monitor_new_items,
        "rootFolderPath": root_folder_path(&artist.path, roots),
        "folder": artist.path.rsplit('/').next().unwrap_or_default(),
        "genres": artist.genres,
        "cleanName": artist.clean_name,
        "sortName": artist.sort_name,
        "tags": artist.tags,
        "added": timestamp(artist.added),
        "ratings": ratings(artist.rating, artist.rating_votes),
        "statistics": {
            "albumCount": artist.album_count,
            "trackFileCount": artist.track_file_count,
            "trackCount": artist.track_count,
            "totalTrackCount": artist.total_track_count,
            "sizeOnDisk": artist.size_on_disk,
            "percentOfTracks": crate::api::album_routes::percent_of_tracks(
                artist.track_file_count,
                artist.track_count,
            ),
        },
    });
    if let Some(artist_type) = &artist.artist_type {
        resource["artistType"] = json!(artist_type);
    }
    if let Some(options) = &artist.add_options {
        resource["addOptions"] = options.clone();
    }
    // Lidarr's `LinkNextPreviousAlbums`: the album without its artist
    // or statistics.
    if let Some(album) = context.next.get(&artist.id) {
        resource["nextAlbum"] = album_resource(album, false, &context.covers);
    }
    if let Some(album) = context.last.get(&artist.id) {
        resource["lastAlbum"] = album_resource(album, false, &context.covers);
    }
    resource
}

/// A MusicBrainz artist not in the library, as Lidarr's lookup shows it:
/// a new `Artist`'s resource with the folder it would get.
pub(crate) fn lookup_resource(artist: &MusicArtist, context: &ArtistContext) -> Value {
    let mut resource = json!({
        "id": 0,
        "status": if artist.ended { "ended" } else { "continuing" },
        "ended": artist.ended,
        "artistName": artist.name,
        "foreignArtistId": artist.foreign_artist_id,
        "tadbId": 0,
        "discogsId": 0,
        "disambiguation": artist.disambiguation,
        "links": artist.links.iter().map(|(name, url)| json!({"url": url, "name": name})).collect::<Vec<_>>(),
        "images": [],
        "members": [],
        "qualityProfileId": 0,
        "metadataProfileId": 0,
        "monitored": false,
        "monitorNewItems": "all",
        "folder": artist_folder(&context.naming, artist),
        "genres": artist.genres,
        "cleanName": clean_artist_name(&artist.name),
        "sortName": normalize_artist_title(&artist.name),
        "tags": [],
        "added": "0001-01-01T00:00:00Z",
        "ratings": json!({"votes": artist.rating_votes, "value": artist.rating.unwrap_or(0.0)}),
    });
    if let Some(artist_type) = &artist.artist_type {
        resource["artistType"] = json!(artist_type);
    }
    resource
}

async fn music_roots(api: &ApiState) -> Result<Vec<String>, ApiError> {
    Ok(music::music_root_folders(&api.pool)
        .await?
        .into_iter()
        .map(|root| root.path)
        .collect())
}

/// The artists' resources, in the order of `ids` (unknown ones left out).
pub(crate) async fn resources(api: &ApiState, ids: &[i32]) -> Result<Vec<Value>, ApiError> {
    let context = ArtistContext::load_for(api, ids).await?;
    let artists: HashMap<i32, ArtistView> = music::artist_views_of(&api.pool, ids)
        .await?
        .into_iter()
        .map(|artist| (artist.id, artist))
        .collect();
    Ok(ids
        .iter()
        .filter_map(|id| artists.get(id))
        .map(|artist| resource(artist, &context))
        .collect())
}

/// Records the pending move and queues Lidarr's `MoveArtistCommand` in
/// the caller's transaction (D177, as D145's).
pub(crate) async fn queue_artist_move(
    api: &ApiState,
    transaction: &mut PgConnection,
    id: i32,
    source: &str,
    destination: &str,
) -> Result<(), ApiError> {
    music::set_artist_pending_path(transaction, id, destination).await?;
    let command = api
        .registry
        .new_command(
            command_names::MOVE_ARTIST,
            json!({"artistId": id, "sourcePath": source, "destinationPath": destination}),
            Priority::Normal,
            Trigger::Manual,
        )
        .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
    commands::push_in(transaction, &command).await?;
    Ok(())
}

pub(crate) async fn artist_resource(api: &ApiState, id: i32) -> Result<Value, ApiError> {
    let context = ArtistContext::load_for(api, &[id]).await?;
    music::artist_views(&api.pool, Some(id))
        .await?
        .first()
        .map(|artist| resource(artist, &context))
        .ok_or(ApiError::NotFound)
}

/// `GET /api/v1/artist`: every artist, or the one with `mbId`.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let only = match query.text("mbId").map(str::trim) {
        Some(mbid) if !mbid.is_empty() => {
            match music::artist_id_by_foreign(&api.pool, &mbid.to_lowercase()).await? {
                Some(id) => Some(id),
                None => return Ok(Json(Vec::new())),
            }
        }
        _ => None,
    };
    // One artist's context only, for `mbId` (the audit's P2).
    let context = match only {
        Some(id) => ArtistContext::load_for(&api, &[id]).await?,
        None => ArtistContext::load(&api).await?,
    };
    let artists = music::artist_views(&api.pool, only).await?;
    // Each artist's images are looked for on disk: off the runtime (D181).
    let resources = tokio::task::spawn_blocking(move || {
        artists
            .iter()
            .map(|artist| resource(artist, &context))
            .collect()
    })
    .await
    .map_err(|error| ApiError::Internal(format!("cover check failed: {error}")))?;
    Ok(Json(resources))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(artist_resource(&api, id).await?))
}

/// `GET /api/v1/artist/lookup?term=`: MusicBrainz's artists, the
/// library's own resource for those already added (Lidarr's
/// `MapSearchResult`).
pub async fn lookup(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let term = query.text("term").unwrap_or_default();
    let found = search_artists(musicbrainz(&api)?, term)
        .await
        .map_err(|error| ApiError::Unavailable(format!("MusicBrainz search failed: {error}")))?;
    // Only the hits already in the library (the audit's P3).
    let mut ids = Vec::new();
    for artist in &found {
        if let Some(id) = music::artist_id_by_foreign(&api.pool, &artist.foreign_artist_id).await? {
            ids.push(id);
        }
    }
    let context = ArtistContext::load_for(&api, &ids).await?;
    let library = music::artist_views_of(&api.pool, &ids).await?;
    Ok(Json(
        found
            .iter()
            .map(|artist| {
                library
                    .iter()
                    .find(|known| known.foreign_artist_id == artist.foreign_artist_id)
                    .map_or_else(
                        || lookup_resource(artist, &context),
                        |known| resource(known, &context),
                    )
            })
            .collect(),
    ))
}

/// The profile rules both POST and PUT apply: `ValidId`, then the
/// `…ExistsValidator`s.
/// Lidarr's profile rules; `prefix` names the properties' parent
/// (`Artist.` in an album's body).
async fn check_profiles(
    api: &ApiState,
    request: &ArtistRequest,
    prefix: &str,
    failures: &mut Failures,
) -> Result<(), ApiError> {
    let quality = request.quality_profile_id.unwrap_or(0);
    let metadata = request.metadata_profile_id.unwrap_or(0);
    let qualities = music::music_quality_profiles(&api.pool).await?;
    let metadatas = music::music_metadata_profiles(&api.pool).await?;
    for (field, display, value, known, code, message) in [
        (
            "QualityProfileId",
            "Quality Profile Id",
            quality,
            qualities.iter().any(|profile| profile.id == quality),
            "QualityProfileExistsValidator",
            "Quality Profile does not exist",
        ),
        (
            "MetadataProfileId",
            "Metadata Profile Id",
            metadata,
            metadatas.iter().any(|profile| profile.id == metadata),
            "MetadataProfileExistsValidator",
            "Metadata profile does not exist",
        ),
    ] {
        let field = format!("{prefix}{field}");
        if value <= 0 {
            failures.add(
                &field,
                "GreaterThanValidator",
                format!("'{display}' must be greater than '0'."),
                json!(value),
            );
        } else if !known {
            failures.add(&field, code, message.to_owned(), json!(value));
        }
    }
    Ok(())
}

/// Lidarr's `AlbumController` rules for an added album's artist, its
/// properties under `Artist.`: a MusicBrainz id, its profiles, then its
/// path, or its root folder when it has none.
pub(crate) async fn album_artist_failures(
    api: &ApiState,
    request: &ArtistRequest,
    failures: &mut Failures,
) -> Result<(), ApiError> {
    if blank(request.foreign_artist_id.as_deref()) {
        failures.empty(
            "Artist.ForeignArtistId",
            "Foreign Artist Id",
            text_value(request.foreign_artist_id.as_deref()),
        );
    }
    check_profiles(api, request, "Artist.", failures).await?;
    let path = request.path.as_deref();
    if !blank(path) {
        let roots = all_root_paths(&api.pool).await?;
        let artists = artist_paths(&api.pool).await?;
        // Lidarr's album rules leave out `ArtistPathValidator`: the
        // library's artist sends its own path.
        let own = match request.foreign_artist_id.as_deref() {
            Some(foreign) if !foreign.trim().is_empty() => {
                music::artist_id_by_foreign(&api.pool, &foreign.trim().to_lowercase()).await?
            }
            _ => None,
        };
        if let Some((code, message)) =
            artist_path_failure(path.unwrap_or_default(), &roots, &artists, own)
        {
            failures.add("Artist.Path", code, message, text_value(path));
        }
        return Ok(());
    }
    let root = request.root_folder_path.as_deref();
    let raw = root.unwrap_or_default();
    if !disk::is_valid_path(raw) {
        failures.add(
            "Artist.RootFolderPath",
            "PathValidator",
            format!("Invalid Path: '{raw}'"),
            text_value(root),
        );
    } else if !music_roots(api).await?.contains(&disk::clean_path(raw)) {
        failures.add(
            "Artist.RootFolderPath",
            "RootFolderExistsValidator",
            format!("Root folder '{raw}' does not exist"),
            text_value(root),
        );
    }
    Ok(())
}

/// The add choices of an `ArtistResource` body (Lidarr's `ToModel`).
pub(crate) fn add_choices(request: &ArtistRequest) -> ArtistAddChoices {
    let path = request.path.as_deref();
    let root = request.root_folder_path.as_deref();
    ArtistAddChoices {
        folder: match path.filter(|path| !path.trim().is_empty()) {
            Some(path) => ArtistFolder::Path(path.to_owned()),
            None => ArtistFolder::Root(root.unwrap_or_default().to_owned()),
        },
        monitored: request.monitored.unwrap_or(true),
        monitor_new_items: request
            .monitor_new_items
            .map_or("all", MonitorNewItems::name)
            .to_owned(),
        quality_profile_id: request.quality_profile_id.unwrap_or(0),
        metadata_profile_id: request.metadata_profile_id.unwrap_or(0),
        tags: request.tags.clone().unwrap_or_default(),
        add_options: request
            .add_options
            .as_ref()
            .map(crate::music_artists::normalized_add_options),
    }
}

/// An artist's add failing, as the API answers it.
pub(crate) fn add_failure(error: ArtistAddError, foreign: &str) -> ApiError {
    match error {
        ArtistAddError::Exists => {
            ApiError::Validation(vec![denkeeper_api::ValidationFailure::rule(
                "ForeignArtistId",
                "ArtistExistsValidator",
                "This artist has already been added.".to_owned(),
                json!(foreign),
            )])
        }
        ArtistAddError::NotFound => {
            ApiError::Validation(vec![denkeeper_api::ValidationFailure::rule(
                "MusicbrainzId",
                "ArtistNotFound",
                "An artist with this ID was not found".to_owned(),
                json!(foreign),
            )])
        }
        error @ ArtistAddError::MusicBrainz(MusicBrainzError::Setup(_)) => {
            ApiError::Internal(error.to_string())
        }
        error @ ArtistAddError::MusicBrainz(_) => ApiError::Unavailable(error.to_string()),
        ArtistAddError::Path(code, message, built) => {
            ApiError::Validation(vec![denkeeper_api::ValidationFailure::rule(
                "Path",
                code,
                message,
                json!(built),
            )])
        }
        ArtistAddError::Database(error) => error.into(),
    }
}

async fn check_tags(api: &ApiState, tags: &[i32]) -> Result<(), ApiError> {
    let known: Vec<i32> = library::tags(&api.pool)
        .await?
        .iter()
        .map(|tag| tag.id)
        .collect();
    if let Some(unknown) = tags.iter().find(|tag| !known.contains(tag)) {
        return Err(ApiError::BadRequest(format!(
            "Tag {unknown} does not exist"
        )));
    }
    Ok(())
}

/// `POST /api/v1/artist`: 201 with the artist, by Lidarr's rules; its
/// refresh is queued with it.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: ArtistRequest = read_body(&headers, &body, "artist")?;
    let roots = all_root_paths(&api.pool).await?;
    let artists = artist_paths(&api.pool).await?;
    let music_roots = music_roots(&api).await?;
    let mut failures = Failures::default();
    check_profiles(&api, &request, "", &mut failures).await?;
    let path = request.path.as_deref();
    let root = request.root_folder_path.as_deref();
    let naming = music::music_naming_config(&api.pool).await?;
    // A folder by MusicBrainz's sort name isn't known before the artist
    // is fetched (Lidarr's `sortName` in the request is the search name,
    // `beatles`), so the root folder isn't checked against it (D192).
    let folder_known = !track_file_name_builder::artist_folder_uses_sort_name(&naming);
    if !blank(path) {
        if let Some((code, message)) =
            artist_path_failure(path.unwrap_or_default(), &roots, &artists, None)
        {
            failures.add("Path", code, message, text_value(path));
        }
    } else if blank(root) {
        failures.add(
            "Path",
            "PathValidator",
            format!("Invalid Path: '{}'", path.unwrap_or_default()),
            text_value(path),
        );
    } else {
        let raw = root.unwrap_or_default();
        if !disk::is_valid_path(raw) {
            failures.add(
                "RootFolderPath",
                "PathValidator",
                format!("Invalid Path: '{raw}'"),
                text_value(root),
            );
        } else if !music_roots.contains(&disk::clean_path(raw)) {
            failures.add(
                "RootFolderPath",
                "RootFolderExistsValidator",
                format!("Root folder '{raw}' does not exist"),
                text_value(root),
            );
        } else if let Some(name) = request
            .artist_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            && folder_known
        {
            let folder = track_file_name_builder::artist_folder(
                &naming,
                &NamingArtist {
                    name: name.to_owned(),
                    foreign_artist_id: request.foreign_artist_id.clone().unwrap_or_default(),
                    ..NamingArtist::default()
                },
            );
            let clean = disk::clean_path(raw);
            let root_name = clean.rsplit('/').next().unwrap_or_default();
            if naming::root_folder_is_series_folder(root_name, &folder) {
                failures.add(
                    "RootFolderPath",
                    "ArtistFolderAsRootFolderValidator",
                    format!("Root folder path '{raw}' contains artist folder '{folder}'"),
                    text_value(root),
                );
            }
        }
    }
    if blank(request.artist_name.as_deref()) {
        failures.empty(
            "ArtistName",
            "Artist Name",
            text_value(request.artist_name.as_deref()),
        );
    }
    let foreign = request
        .foreign_artist_id
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if foreign.is_empty() {
        failures.empty(
            "ForeignArtistId",
            "Foreign Artist Id",
            text_value(request.foreign_artist_id.as_deref()),
        );
    } else if music::artist_id_by_foreign(&api.pool, &foreign)
        .await?
        .is_some()
    {
        failures.add(
            "ForeignArtistId",
            "ArtistExistsValidator",
            "This artist has already been added.".to_owned(),
            json!(foreign),
        );
    }
    failures.into_result()?;
    check_tags(&api, &request.tags.clone().unwrap_or_default()).await?;
    let choices = add_choices(&request);
    let refresh = api
        .registry
        .new_command(
            command_names::REFRESH_ARTIST,
            Value::Null,
            Priority::Normal,
            Trigger::Unspecified,
        )
        .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
    let id = music_artists::add_artist(&api.pool, musicbrainz(&api)?, &foreign, &choices, refresh)
        .await
        .map_err(|error| add_failure(error, &foreign))?;
    let location = format!("{}/api/v1/artist/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(artist_resource(&api, id).await?),
    )
        .into_response())
}

/// `PUT /api/v1/artist/{id}`: 202 with the artist. The path, monitoring,
/// profiles and tags change. With `moveFiles=true` a new path is where
/// `MoveArtist` moves the folder to: the path changes once it has moved
/// (as D145's movies; Lidarr sets it at once and reverts it on failure).
/// Without, the path changes and the track files' paths follow, as
/// Lidarr's `ArtistMovedEvent` has them; an artist being moved keeps its
/// path.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let move_files = Query::parse(raw.as_deref())?.bool("moveFiles", false)?;
    let request: ArtistRequest = read_body(&headers, &body, "artist")?;
    let current = music::artist_views(&api.pool, Some(id))
        .await?
        .pop()
        .ok_or(ApiError::NotFound)?;
    let mut failures = Failures::default();
    check_profiles(&api, &request, "", &mut failures).await?;
    let path = request
        .path
        .clone()
        .filter(|path| !path.trim().is_empty())
        .unwrap_or_else(|| current.path.clone());
    let roots = all_root_paths(&api.pool).await?;
    let artists = artist_paths(&api.pool).await?;
    if let Some((code, message)) = artist_path_failure(&path, &roots, &artists, Some(id)) {
        failures.add("Path", code, message, json!(path));
    }
    failures.into_result()?;
    let tags = request.tags.clone().unwrap_or_else(|| current.tags.clone());
    check_tags(&api, &tags).await?;
    let path = disk::clean_path(&path);
    let mut transaction = api.pool.begin().await?;
    let (stored_path, pending) = music::artist_path_for_move(&mut transaction, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let changed = path != disk::clean_path(&stored_path);
    let saved_path = if pending.is_some() && changed {
        tracing::warn!(
            artist_id = id,
            "artist is already being moved; path not changed"
        );
        stored_path.clone()
    } else if move_files && changed {
        queue_artist_move(&api, &mut transaction, id, &stored_path, &path).await?;
        stored_path.clone()
    } else {
        if changed {
            music::repath_track_files(&mut transaction, &disk::clean_path(&stored_path), &path)
                .await?;
        }
        path
    };
    let edit = ArtistEdit {
        path: saved_path,
        monitored: request.monitored.unwrap_or(current.monitored),
        monitor_new_items: request.monitor_new_items.map_or_else(
            || current.monitor_new_items.clone(),
            |value| value.name().to_owned(),
        ),
        quality_profile_id: request
            .quality_profile_id
            .unwrap_or(current.quality_profile_id),
        metadata_profile_id: request
            .metadata_profile_id
            .unwrap_or(current.metadata_profile_id),
        tags,
    };
    if !music::update_artist(&mut transaction, id, &edit).await? {
        return Err(ApiError::NotFound);
    }
    transaction.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(artist_resource(&api, id).await?)).into_response())
}

/// `DELETE /api/v1/artist/{id}`: 200 whether or not it existed, as
/// upstream; with `deleteFiles=true` its folder goes too (recycled as a
/// deleted series' is); with `addImportListExclusion=true` music lists
/// won't add it again.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<StatusCode, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    remove_artist(
        &api,
        id,
        query.bool("deleteFiles", false)?,
        query.bool("addImportListExclusion", false)?,
    )
    .await?;
    Ok(StatusCode::OK)
}

/// Deletes the artist (nothing when there is none); with `delete_files`
/// its folder goes too, after the delete, in the background; with
/// `exclude` it is excluded from import lists (Lidarr's
/// `ArtistsDeletedEvent` handler: by MusicBrainz id, under its name). The
/// exclusion, the delete and its notice commit together, as a series'
/// and a movie's do.
pub(crate) async fn remove_artist(
    api: &ApiState,
    id: i32,
    delete_files: bool,
    exclude: bool,
) -> Result<(), ApiError> {
    let excluded = if exclude {
        music::artist_views(&api.pool, Some(id)).await?.pop()
    } else {
        None
    };
    // Lidarr's `ArtistsDeletedEvent` notice, taken while the artist (and
    // the tags connections match) is still there, and queued with the
    // delete in one transaction, as the series' and movies' are.
    let mut transaction = api.pool.begin().await?;
    let mut notice = crate::notifications::notice_builder::artist_notice(
        &mut transaction,
        denkeeper_notifications::Event::ArtistDelete,
        id,
        &[],
    )
    .await?;
    // Its downloads, removed from the client after (D188): read before
    // the delete clears their links, and committed with it, so the
    // worker never sees the command while the artist is still there
    // (D192).
    crate::downloads::cleanup::queue_deleted_downloads(&mut transaction, "music", id).await?;
    let deleted = music::delete_artist(&mut transaction, id).await?;
    if deleted.is_some()
        && let Some(artist) = &excluded
    {
        music::exclude_music(&mut transaction, &artist.foreign_artist_id, &artist.name).await?;
    }
    if deleted.is_some() && notice.artist.is_some() {
        notice.deleted_files = delete_files;
        crate::notifications::notice_builder::queue(&mut transaction, &notice).await?;
    }
    transaction.commit().await?;
    if let Some(path) = deleted {
        tracing::info!(artist_id = id, delete_files, "artist deleted");
        if delete_files {
            let pool = api.pool.clone();
            tokio::spawn(async move {
                crate::import::series_folder::delete_series_folder(
                    &pool,
                    denkeeper_profiles::Library::Music,
                    path,
                )
                .await;
            });
        }
    }
    Ok(())
}
