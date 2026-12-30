//! Lidarr's `/api/v1/album` and `/api/v1/search` (D177): library
//! albums listed, read, edited, monitored and deleted; albums and
//! artists found on MusicBrainz. Ported from Lidarr's `AlbumController`,
//! `AlbumControllerWithSignalR`, `AlbumLookupController`,
//! `SearchController`, `AlbumResource` and `AlbumReleaseResource`
//! (GPLv3, Copyright Team Lidarr).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_db::music::{
    self, AlbumEdit, AlbumSelection, AlbumView, ArtistView, ReleaseView, TrackSelection, TrackView,
};
use denkeeper_matching::iso_countries::find_iso_country;
use denkeeper_metadata::{AlbumHit, MusicAlbum, SearchHit, search_albums, search_all};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::{
    ArtistContext, ArtistRequest, Covers, add_choices, add_failure, album_artist_failures,
    lookup_resource, musicbrainz, resource as artist_json,
};
use crate::api::body::read_body;
use crate::api::query::Query;
use crate::api::series_add::{Failures, text_value};
use crate::music_artists::ArtistAddError;
use crate::music_artists::{AlbumAddChoices, AlbumAddError, add_album};
use crate::music_import::track_file_deletion::recycle_album_files;
use denkeeper_api::ValidationFailure;
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{Priority, Trigger};

/// Null fields left out, as Lidarr writes them.
pub(crate) fn without_nulls(mut resource: Value) -> Value {
    if let Some(object) = resource.as_object_mut() {
        object.retain(|_, value| !value.is_null());
    }
    resource
}

/// Lidarr's `PercentOfTracks`: track files over tracks, 0 without tracks.
pub(crate) fn percent_of_tracks(track_files: i64, tracks: i64) -> f64 {
    if tracks == 0 {
        return 0.0;
    }
    track_files as f64 / tracks as f64 * 100.0
}

fn release_date(date: Option<chrono::NaiveDate>) -> Value {
    date.map_or(Value::Null, |date| {
        json!(format!("{}T00:00:00Z", date.format("%Y-%m-%d")))
    })
}

/// Lidarr's release `Format`: the media's formats in medium order, each
/// once, `2xCD` when repeated.
fn release_format(media: &Value) -> String {
    let mut media: Vec<(i64, String)> = media
        .as_array()
        .map(|media| {
            media
                .iter()
                .map(|medium| {
                    (
                        medium["mediumNumber"].as_i64().unwrap_or(0),
                        medium["mediumFormat"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    media.sort_by_key(|(number, _)| *number);
    let mut groups: Vec<(String, usize)> = Vec::new();
    for (_, format) in media {
        match groups.iter_mut().find(|(known, _)| *known == format) {
            Some((_, count)) => *count += 1,
            None => groups.push((format, 1)),
        }
    }
    groups
        .into_iter()
        .map(|(format, count)| {
            if count == 1 {
                format
            } else {
                format!("{count}x{format}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `MediumCount`: the media numbered above zero.
fn medium_count(media: &Value) -> usize {
    media.as_array().map_or(0, |media| {
        media
            .iter()
            .filter(|medium| medium["mediumNumber"].as_i64().unwrap_or(0) > 0)
            .count()
    })
}

fn release_resource(release: &ReleaseView) -> Value {
    json!({
        "id": release.id,
        "albumId": release.album_id,
        "foreignReleaseId": release.foreign_release_id,
        "title": release.title,
        "status": release.status,
        "duration": release.duration,
        "trackCount": release.track_count,
        "media": release.media,
        "mediumCount": medium_count(&release.media),
        "disambiguation": release.disambiguation,
        // Stored as MusicBrainz's codes; Lidarr shows the names.
        "country": release
            .countries
            .iter()
            .map(|code| find_iso_country(code).map_or(code.as_str(), |country| country.name))
            .collect::<Vec<_>>(),
        "label": release.labels,
        "format": release_format(&release.media),
        "monitored": release.monitored,
    })
}

/// A library album as Lidarr's `AlbumResource`, with its statistics
/// when the list or item reads them; the artist is the caller's.
pub(crate) fn album_resource(album: &AlbumView, statistics: bool, covers: &Covers) -> Value {
    let selected = album.releases.iter().find(|release| release.monitored);
    let media = selected.map_or_else(|| json!([]), |release| release.media.clone());
    let mut resource = without_nulls(json!({
        "id": album.id,
        "title": album.title,
        "disambiguation": album.disambiguation,
        "artistId": album.artist_id,
        "foreignAlbumId": album.foreign_album_id,
        "monitored": album.monitored,
        "anyReleaseOk": album.any_release_ok,
        "profileId": album.profile_id,
        "duration": selected.map_or(0, |release| release.duration),
        "albumType": album.album_type,
        "secondaryTypes": album.secondary_types,
        "mediumCount": medium_count(&media),
        "ratings": {"votes": 0, "value": 0.0},
        "releaseDate": release_date(album.release_date),
        "releases": album.releases.iter().map(release_resource).collect::<Vec<_>>(),
        "genres": [],
        "media": media,
        "images": covers.album_images(&album.images, album.id),
        "links": [],
    }));
    if statistics {
        resource["statistics"] = json!({
            "trackFileCount": album.track_file_count,
            "trackCount": album.track_count,
            "totalTrackCount": album.total_track_count,
            "sizeOnDisk": album.size_on_disk,
            "percentOfTracks": percent_of_tracks(album.track_file_count, album.track_count),
        });
    }
    resource
}

/// An album MusicBrainz found that isn't in the library: a new album's
/// resource, without releases (a search doesn't fetch them).
fn new_album_resource(album: &MusicAlbum) -> Value {
    without_nulls(json!({
        "id": 0,
        "title": album.title,
        "disambiguation": album.disambiguation,
        "artistId": 0,
        "foreignAlbumId": album.foreign_album_id,
        "monitored": false,
        "anyReleaseOk": true,
        "profileId": 0,
        "duration": 0,
        "albumType": album.album_type,
        "secondaryTypes": album.secondary_types,
        "mediumCount": 0,
        "ratings": {"votes": 0, "value": 0.0},
        "releaseDate": release_date(album.release_date),
        "releases": [],
        "genres": [],
        "media": [],
        "images": [],
        "links": [],
    }))
}

/// What lookups and searches read of the library to show what's
/// already in it.
struct Library {
    context: ArtistContext,
    artists: Vec<ArtistView>,
    albums: Vec<AlbumView>,
}

impl Library {
    /// Only what the hits name: the stored albums among `albums` and the
    /// library artists among `artists` and those albums' artists, not the
    /// whole library per search (the audit's P3).
    async fn load_for(api: &ApiState, artists: &[&str], albums: &[&str]) -> Result<Self, ApiError> {
        let mut album_ids = Vec::new();
        for foreign in albums {
            if let Some(id) = music::album_id_by_foreign(&api.pool, foreign).await? {
                album_ids.push(id);
            }
        }
        let albums = if album_ids.is_empty() {
            Vec::new()
        } else {
            music::album_views(
                &api.pool,
                &AlbumSelection {
                    album_ids: Some(album_ids),
                    ..AlbumSelection::default()
                },
            )
            .await?
        };
        let mut artist_ids: Vec<i32> = albums.iter().map(|album| album.artist_id).collect();
        for foreign in artists {
            if let Some(id) = music::artist_id_by_foreign(&api.pool, foreign).await? {
                artist_ids.push(id);
            }
        }
        artist_ids.sort_unstable();
        artist_ids.dedup();
        Ok(Self {
            context: ArtistContext::load_for(api, &artist_ids).await?,
            artists: music::artist_views_of(&api.pool, &artist_ids).await?,
            albums,
        })
    }

    fn artist(&self, foreign_artist_id: &str) -> Option<Value> {
        self.artists
            .iter()
            .find(|artist| artist.foreign_artist_id == foreign_artist_id)
            .map(|artist| artist_json(artist, &self.context))
    }

    fn artist_by_id(&self, id: i32) -> Option<Value> {
        self.artists
            .iter()
            .find(|artist| artist.id == id)
            .map(|artist| artist_json(artist, &self.context))
    }

    /// The library's album with its artist, or the found one with its
    /// first credited artist.
    fn album(&self, hit: &AlbumHit) -> Value {
        if let Some(album) = self
            .albums
            .iter()
            .find(|album| album.foreign_album_id == hit.album.foreign_album_id)
        {
            let mut resource = album_resource(album, true, &self.context.covers);
            if let Some(artist) = self.artist_by_id(album.artist_id) {
                resource["artist"] = artist;
            }
            return resource;
        }
        let mut resource = new_album_resource(&hit.album);
        if let Some(artist) = &hit.artist {
            resource["artist"] = self
                .artist(&artist.foreign_artist_id)
                .unwrap_or_else(|| lookup_resource(artist, &self.context));
        }
        resource
    }
}

fn search_failed(error: impl std::fmt::Display) -> ApiError {
    ApiError::Unavailable(format!("MusicBrainz search failed: {error}"))
}

/// `GET /api/v1/album`: every library album, an artist's, one by its
/// MusicBrainz id (or all its artist's with `includeAllArtistAlbums`)
/// or those with `albumIds`; with statistics, without the artist.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let covers = Covers::of(&api);
    let artist_id = query.int("artistId")?;
    let album_ids = query.ints("albumIds")?;
    let foreign = query
        .text("foreignAlbumId")
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_lowercase);
    let selection = if let Some(artist_id) = artist_id {
        AlbumSelection {
            artist_id: Some(artist_id),
            ..AlbumSelection::default()
        }
    } else if let Some(foreign) = foreign {
        let found = music::album_views(
            &api.pool,
            &AlbumSelection {
                foreign_album_id: Some(foreign),
                ..AlbumSelection::default()
            },
        )
        .await?;
        let Some(album) = found.first() else {
            return Ok(Json(Vec::new()));
        };
        if !query.bool("includeAllArtistAlbums", false)? {
            return Ok(Json(vec![album_resource(album, true, &covers)]));
        }
        AlbumSelection {
            artist_id: Some(album.artist_id),
            ..AlbumSelection::default()
        }
    } else if album_ids.is_empty() {
        AlbumSelection::default()
    } else {
        AlbumSelection {
            album_ids: Some(album_ids),
            ..AlbumSelection::default()
        }
    };
    let albums = music::album_views(&api.pool, &selection).await?;
    // Each album's covers are looked for on disk: off the runtime (D181).
    let resources = tokio::task::spawn_blocking(move || {
        albums
            .iter()
            .map(|album| album_resource(album, true, &covers))
            .collect()
    })
    .await
    .map_err(|error| ApiError::Internal(format!("cover check failed: {error}")))?;
    Ok(Json(resources))
}

pub(crate) async fn album_with_artist(api: &ApiState, id: i32) -> Result<Value, ApiError> {
    let album = music::album_views(
        &api.pool,
        &AlbumSelection {
            album_ids: Some(vec![id]),
            ..AlbumSelection::default()
        },
    )
    .await?
    .pop()
    .ok_or(ApiError::NotFound)?;
    let mut resource = album_resource(&album, true, &Covers::of(api));
    let context = ArtistContext::load_for(api, &[album.artist_id]).await?;
    if let Some(artist) = music::artist_views(&api.pool, Some(album.artist_id))
        .await?
        .first()
    {
        resource["artist"] = artist_json(artist, &context);
    }
    Ok(resource)
}

/// `GET /api/v1/album/{id}`: the album with its artist.
pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(album_with_artist(&api, id).await?))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ReleaseRequest {
    id: i32,
    monitored: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AlbumRequest {
    monitored: Option<bool>,
    any_release_ok: Option<bool>,
    releases: Option<Vec<ReleaseRequest>>,
}

/// `PUT /api/v1/album/{id}`: 202 with the album. Lidarr's `ToModel`
/// takes the album's monitoring, `anyReleaseOk` and which release is
/// monitored.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: AlbumRequest = read_body(&headers, &body, "album")?;
    let current = music::album_views(
        &api.pool,
        &AlbumSelection {
            album_ids: Some(vec![id]),
            ..AlbumSelection::default()
        },
    )
    .await?
    .pop()
    .ok_or(ApiError::NotFound)?;
    let edit = AlbumEdit {
        monitored: request.monitored.unwrap_or(current.monitored),
        any_release_ok: request.any_release_ok.unwrap_or(current.any_release_ok),
        monitored_release: request
            .releases
            .as_deref()
            .and_then(|releases| releases.iter().find(|release| release.monitored))
            .map(|release| release.id),
    };
    if !music::update_album(&api.pool, id, &edit).await? {
        return Err(ApiError::NotFound);
    }
    let old_release = current
        .releases
        .iter()
        .find(|release| release.monitored)
        .map(|release| release.id);
    let new_release = edit
        .monitored_release
        .filter(|release| current.releases.iter().any(|known| known.id == *release))
        .or(old_release);
    if new_release != old_release || (!current.any_release_ok && edit.any_release_ok) {
        crate::music_import::music_disk_scan::rescan_album_files(&api.pool, id).await?;
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(album_with_artist(&api, id).await?),
    )
        .into_response())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AddAlbumOptions {
    search_for_new_album: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AlbumAddRequest {
    foreign_album_id: Option<String>,
    monitored: bool,
    any_release_ok: bool,
    add_options: Option<AddAlbumOptions>,
    artist: Option<ArtistRequest>,
}

/// `POST /api/v1/album`: 201 with the album, by Lidarr's `AlbumController`
/// rules (its artist's under `Artist.`, checked whether or not the
/// library has the artist); the artist is added when new, and the album
/// or its artist refreshed.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: AlbumAddRequest = read_body(&headers, &body, "album")?;
    let mut failures = Failures::default();
    let foreign = request
        .foreign_album_id
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if foreign.is_empty() {
        failures.empty(
            "ForeignAlbumId",
            "Foreign Album Id",
            text_value(request.foreign_album_id.as_deref()),
        );
    } else if music::album_id_by_foreign(&api.pool, &foreign)
        .await?
        .is_some()
    {
        failures.add(
            "ForeignAlbumId",
            "AlbumExistsValidator",
            "This album has already been added.".to_owned(),
            json!(foreign),
        );
    }
    match &request.artist {
        None => failures.add(
            "Artist",
            "NotNullValidator",
            "'Artist' must not be empty.".to_owned(),
            Value::Null,
        ),
        Some(artist) => album_artist_failures(&api, artist, &mut failures).await?,
    }
    failures.into_result()?;
    let Some(artist) = &request.artist else {
        return Err(ApiError::Internal("no artist".to_owned()));
    };
    let choices = AlbumAddChoices {
        monitored: request.monitored,
        any_release_ok: request.any_release_ok,
        search_for_new_album: request
            .add_options
            .as_ref()
            .is_some_and(|options| options.search_for_new_album),
        artist: add_choices(artist),
    };
    let command = |name: &str| {
        api.registry
            .new_command(name, Value::Null, Priority::Normal, Trigger::Unspecified)
            .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))
    };
    let id = match add_album(
        &api.pool,
        musicbrainz(&api)?,
        &foreign,
        &choices,
        command(command_names::REFRESH_ARTIST)?,
        command(command_names::REFRESH_ALBUM)?,
    )
    .await
    {
        Ok(id) => id,
        Err(AlbumAddError::Exists) => {
            return Err(ApiError::Validation(vec![ValidationFailure::rule(
                "ForeignAlbumId",
                "AlbumExistsValidator",
                "This album has already been added.".to_owned(),
                json!(foreign),
            )]));
        }
        Err(AlbumAddError::NotFound) => {
            return Err(ApiError::Validation(vec![ValidationFailure::rule(
                "MusicbrainzId",
                "",
                "An album with this ID was not found".to_owned(),
                json!(foreign),
            )]));
        }
        Err(AlbumAddError::MusicBrainz(error)) => {
            return Err(add_failure(ArtistAddError::MusicBrainz(error), &foreign));
        }
        Err(AlbumAddError::Artist(error)) => {
            let foreign_artist = artist.foreign_artist_id.as_deref().unwrap_or_default();
            return Err(add_failure(error, foreign_artist));
        }
        Err(AlbumAddError::Database(error)) => return Err(error.into()),
    };
    let location = format!("{}/api/v1/album/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(album_with_artist(&api, id).await?),
    )
        .into_response())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MonitorRequest {
    album_ids: Vec<i32>,
    monitored: bool,
}

/// `PUT /api/v1/album/monitor`: 202 with the albums.
pub async fn monitor(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MonitorRequest = read_body(&headers, &body, "albums")?;
    let covers = Covers::of(&api);
    let ids = music::set_album_monitoring(&api.pool, &request.album_ids, request.monitored).await?;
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
    let resources: Vec<Value> = albums
        .iter()
        .map(|album| album_resource(album, true, &covers))
        .collect();
    Ok((StatusCode::ACCEPTED, Json(resources)).into_response())
}

/// `DELETE /api/v1/album/{id}`: 200; 404 for an unknown album, as
/// upstream's `GetAlbum`. With `deleteFiles` its track files go to the
/// recycle bin (Lidarr's `AlbumDeletedEvent` handlers), else they stay as
/// unmapped files. With `addImportListExclusion` it is excluded, as
/// `Artist - Album` (Lidarr's `AlbumDeletedEvent` handler), so the
/// artist's refreshes leave it out. The exclusion, the delete and its
/// notice commit together; the files go after.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<StatusCode, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let delete_files = query.bool("deleteFiles", false)?;
    let exclude = query.bool("addImportListExclusion", false)?;
    let artist = match music::album_artist(&api.pool, id).await? {
        Some(artist_id) => music::artist_views(&api.pool, Some(artist_id)).await?.pop(),
        None => None,
    };
    let album = match &artist {
        Some(_) if exclude => music::album_views(
            &api.pool,
            &AlbumSelection {
                album_ids: Some(vec![id]),
                ..AlbumSelection::default()
            },
        )
        .await?
        .pop(),
        _ => None,
    };
    let artist_path = artist.as_ref().map(|artist| artist.path.clone());
    // With the files, their extras go to the recycle bin too (Lidarr's
    // `TrackFileDeletedEvent` per file).
    let extras = if delete_files {
        let files: Vec<i32> =
            music::track_files(&api.pool, &music::TrackFileSelection::Albums(vec![id]))
                .await?
                .into_iter()
                .map(|file| file.id)
                .collect();
        music::music_extra_files(&api.pool, None, &files).await?
    } else {
        Vec::new()
    };
    // The exclusion, the delete and its notice in one transaction: no
    // exclusion without the delete, and no delete without either.
    let mut transaction = api.pool.begin().await?;
    if let (Some(artist), Some(album)) = (&artist, &album) {
        let name = format!("{} - {}", artist.name, album.title);
        music::exclude_music(&mut transaction, &album.foreign_album_id, &name).await?;
    }
    // Lidarr's `AlbumDeletedEvent` notice, read before the album goes.
    let notice = match &artist {
        Some(artist) => {
            let mut notice = crate::notifications::notice_builder::artist_notice(
                &mut transaction,
                denkeeper_notifications::Event::AlbumDelete,
                artist.id,
                &[id],
            )
            .await?;
            notice.deleted_files = delete_files;
            Some(notice).filter(|notice| !notice.albums.is_empty())
        }
        None => None,
    };
    // Nothing deleted: the transaction rolls back, the exclusion with it.
    let Some(paths) = music::delete_album_in(&mut transaction, id, delete_files).await? else {
        return Err(ApiError::NotFound);
    };
    if let Some(notice) = &notice {
        crate::notifications::notice_builder::queue(&mut transaction, notice).await?;
    }
    transaction.commit().await?;
    tracing::info!(album_id = id, delete_files, exclude, "album deleted");
    if let Some(artist_path) = artist_path.filter(|_| !paths.is_empty()) {
        let media = crate::media_settings::media_management(&api.pool).await?;
        if crate::dry_run::active() {
            // Planned (D178): the album's records went, its files stay.
            for path in &paths {
                crate::dry_run::plan_paths(
                    &api.pool,
                    denkeeper_profiles::Library::Music,
                    crate::dry_run::PlannedKind::DeleteFile,
                    &artist_path,
                    std::path::Path::new(path),
                    std::path::Path::new(&media.recycle_bin),
                )
                .await;
            }
            return Ok(StatusCode::OK);
        }
        crate::blocking::run("recycle album files", move || {
            crate::music_import::music_extras::recycle_music_extras(&media.recycle_bin, &extras);
            recycle_album_files(
                &media.recycle_bin,
                &paths,
                std::path::Path::new(&artist_path),
                media.delete_empty_folders,
            );
        })
        .await;
    }
    Ok(StatusCode::OK)
}

/// `GET /api/v1/album/lookup?term=`: MusicBrainz's albums with their
/// artists; the library's own resource for those already added.
pub async fn lookup(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let term = query.text("term").unwrap_or_default();
    let found = search_albums(musicbrainz(&api)?, term)
        .await
        .map_err(search_failed)?;
    let artists: Vec<&str> = found
        .iter()
        .filter_map(|hit| hit.artist.as_ref())
        .map(|artist| artist.foreign_artist_id.as_str())
        .collect();
    let albums: Vec<&str> = found
        .iter()
        .map(|hit| hit.album.foreign_album_id.as_str())
        .collect();
    let library = Library::load_for(&api, &artists, &albums).await?;
    Ok(Json(found.iter().map(|hit| library.album(hit)).collect()))
}

/// `GET /api/v1/search?term=`: artists and albums, numbered from 1, as
/// Lidarr's `SearchController`.
pub async fn search(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let term = query.text("term").unwrap_or_default();
    let found = search_all(musicbrainz(&api)?, term)
        .await
        .map_err(search_failed)?;
    let mut artists: Vec<&str> = Vec::new();
    let mut albums: Vec<&str> = Vec::new();
    for hit in &found {
        match hit {
            SearchHit::Artist(artist) => artists.push(&artist.foreign_artist_id),
            SearchHit::Album(hit) => {
                albums.push(&hit.album.foreign_album_id);
                if let Some(artist) = &hit.artist {
                    artists.push(&artist.foreign_artist_id);
                }
            }
        }
    }
    let library = Library::load_for(&api, &artists, &albums).await?;
    Ok(Json(
        found
            .iter()
            .zip(1..)
            .map(|(hit, id)| match hit {
                SearchHit::Artist(artist) => json!({
                    "id": id,
                    "foreignId": artist.foreign_artist_id,
                    "artist": library
                        .artist(&artist.foreign_artist_id)
                        .unwrap_or_else(|| lookup_resource(artist, &library.context)),
                }),
                SearchHit::Album(hit) => json!({
                    "id": id,
                    "foreignId": hit.album.foreign_album_id,
                    "album": library.album(hit),
                }),
            })
            .collect(),
    ))
}

pub(crate) fn track_resource(track: &TrackView) -> Value {
    json!({
        "id": track.id,
        "artistId": track.artist_id,
        "foreignTrackId": track.foreign_track_id,
        "foreignRecordingId": track.foreign_recording_id,
        "trackFileId": track.track_file_id.unwrap_or(0),
        "albumId": track.album_id,
        "explicit": false,
        "absoluteTrackNumber": track.absolute_track_number,
        "trackNumber": track.track_number,
        "title": track.title,
        "duration": track.duration,
        "mediumNumber": track.medium_number,
        "hasFile": track.track_file_id.is_some(),
        "ratings": {"votes": 0, "value": 0.0},
    })
}

/// `GET /api/v1/track`: Lidarr's `GetTracks`. An artist's (without
/// `albumId`), a release's, an album's monitored release's, or by ids;
/// 400 without any of them.
pub async fn tracks(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let artist_id = query.int("artistId")?;
    let album_id = query.int("albumId")?;
    let release_id = query.int("albumReleaseId")?;
    let track_ids = query.ints("trackIds")?;
    let selection = match (artist_id, album_id, release_id) {
        (Some(artist), None, _) => TrackSelection::Artist(artist),
        (_, _, Some(release)) => TrackSelection::Release(release),
        (_, Some(album), None) => TrackSelection::Album(album),
        (None, None, None) if !track_ids.is_empty() => TrackSelection::Ids(track_ids),
        (None, None, None) => {
            return Err(ApiError::BadRequest(
                "One of artistId, albumId, albumReleaseId or trackIds must be provided".to_owned(),
            ));
        }
    };
    Ok(Json(
        music::track_views(&api.pool, &selection)
            .await?
            .iter()
            .map(track_resource)
            .collect(),
    ))
}

/// `GET /api/v1/track/{id}`.
pub async fn track(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    music::track_views(&api.pool, &TrackSelection::Ids(vec![id]))
        .await?
        .first()
        .map(|track| Json(track_resource(track)))
        .ok_or(ApiError::NotFound)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn release_formats_count_repeated_media() {
        let media = json!([
            {"mediumNumber": 3, "mediumFormat": "DVD-Video"},
            {"mediumNumber": 1, "mediumFormat": "CD"},
            {"mediumNumber": 2, "mediumFormat": "CD"},
        ]);
        assert_eq!(release_format(&media), "2xCD, DVD-Video");
        assert_eq!(medium_count(&media), 3);
        assert_eq!(release_format(&json!([])), "");
    }
}
