//! Lidarr's `/api/v1/queue` reads (`QueueController.GetQueue`,
//! `QueueStatusController`, `QueueDetailsController`; D177): the music
//! clients' downloads not finished with, one item per album as Lidarr's
//! `QueueService.MapQueue` lists them. The music has no pending releases
//! yet, so the queue is its downloads alone. Ported from Lidarr's
//! `QueueController`, `QueueService`, `QueueResource` and the status and
//! details controllers (GPLv3, Copyright Team Lidarr).

use std::cmp::Ordering;
use std::collections::HashMap;

use axum::Json;
use axum::extract::{RawQuery, State};
use chrono::{DateTime, NaiveDate, Utc};
use denkeeper_api::PagingResource;
use denkeeper_db::downloads::{self, StatusMessage};
use denkeeper_db::music::{self, AlbumSelection, AlbumView};
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use denkeeper_parser::music_title_parser::{parse_album_title, remove_file_extension};
use serde_json::{Value, json};

use crate::api::album_routes::{album_resource, without_nulls};
use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::Covers;
use crate::api::music_history_routes::RecordedArtists;
use crate::api::music_release_routes::{quality_json, quality_weight};
use crate::api::query::Query;
use crate::music_search::music_grab::music_flag_bits;
use crate::upstream_hash::hash_int31;

/// One queue item (Lidarr's `Queue`): a download, or one of its albums.
struct Entry {
    id: i32,
    artist_id: Option<i32>,
    album_id: Option<i32>,
    /// The client's title, for the custom formats.
    release_title: String,
    /// Without a media extension (Lidarr's `RemoveFileExtension`).
    title: String,
    size: i64,
    size_left: i64,
    time_left_ms: Option<i64>,
    estimated: Option<DateTime<Utc>>,
    added: Option<DateTime<Utc>>,
    /// `DownloadItemStatus`.
    status: String,
    tracked_status: String,
    tracked_state: String,
    messages: Vec<StatusMessage>,
    error_message: Option<String>,
    download_id: String,
    protocol: String,
    download_client: String,
    post_import_category: bool,
    indexer: Option<String>,
    output_path: String,
    quality: MusicQualityModel,
    indexer_flags: i32,
    download_forced: bool,
}

impl Entry {
    /// The progress Lidarr's tie-break reads.
    fn progress(&self) -> f64 {
        if self.size == 0 {
            0.0
        } else {
            100.0 - (self.size_left as f64 / self.size as f64 * 100.0)
        }
    }
}

/// The queue with the artists and albums it names.
struct MusicQueue {
    entries: Vec<Entry>,
    artists: RecordedArtists,
    albums: HashMap<i32, AlbumView>,
}

/// Lidarr's `QueueService`: each download in the order the client gives
/// the time left, one item per album it holds, or one without an album.
async fn music_queue(api: &ApiState) -> Result<MusicQueue, ApiError> {
    let downloads = downloads::music_queue_downloads(&api.pool).await?;
    let artist_ids: Vec<i32> = downloads.iter().filter_map(|row| row.artist_id).collect();
    let artists = RecordedArtists::load(api, &artist_ids).await?;
    let album_ids: Vec<i32> = downloads
        .iter()
        .flat_map(|row| row.album_ids.iter().copied())
        .collect();
    let albums: HashMap<i32, AlbumView> = if album_ids.is_empty() {
        HashMap::new()
    } else {
        music::album_views(
            &api.pool,
            &AlbumSelection {
                album_ids: Some(album_ids),
                ..AlbumSelection::default()
            },
        )
        .await?
        .into_iter()
        .map(|album| (album.id, album))
        .collect()
    };
    let now = Utc::now();
    let mut entries = Vec::with_capacity(downloads.len());
    for row in downloads {
        let artist_id = row.artist_id.filter(|id| artists.knows(*id));
        let grabs = music::music_grabs_of_download(&api.pool, &row.view.download_id).await?;
        let grab = grabs.first();
        // The title's quality, else the grab's (Lidarr's history
        // fallback), else Unknown.
        let quality = parse_album_title(&row.view.title)
            .or_else(|| grab.and_then(|grab| parse_album_title(&grab.source_title)))
            .map_or_else(MusicQualityModel::default, |parsed| parsed.quality);
        let indexer_flags = grab
            .and_then(|grab| grab.data["indexerFlags"].as_str())
            .map_or(0, music_flag_bits);
        let download_forced = grab
            .and_then(|grab| grab.data["downloadForced"].as_str())
            .is_some_and(|forced| forced.trim().eq_ignore_ascii_case("true"));
        let mut album_ids: Vec<Option<i32>> = match artist_id {
            Some(artist_id) => row
                .album_ids
                .iter()
                .copied()
                .filter(|id| {
                    albums
                        .get(id)
                        .is_some_and(|album| album.artist_id == artist_id)
                })
                .map(Some)
                .collect(),
            None => Vec::new(),
        };
        if album_ids.is_empty() {
            album_ids.push(None);
        }
        let view = &row.view;
        for album_id in album_ids {
            entries.push(Entry {
                id: hash_int31(&format!(
                    "trackedDownload-{}-{}-album{}",
                    row.download_client_id,
                    view.download_id,
                    album_id.unwrap_or(0)
                )),
                artist_id,
                album_id,
                release_title: view.title.clone(),
                title: remove_file_extension(&view.title),
                size: view.total_size,
                size_left: view.remaining_size,
                time_left_ms: view.remaining_ms,
                estimated: view
                    .remaining_ms
                    .and_then(|ms| now.checked_add_signed(chrono::Duration::milliseconds(ms))),
                added: row.added,
                status: view.client_status.clone(),
                tracked_status: row.status.clone(),
                tracked_state: row.state.clone(),
                messages: row.status_messages.clone(),
                error_message: view.client_message.clone(),
                download_id: view.download_id.clone(),
                protocol: row.protocol.clone(),
                download_client: row.download_client_name.clone(),
                post_import_category: view.has_post_import_category,
                indexer: row.indexer.clone(),
                output_path: view.output_path.clone(),
                quality,
                indexer_flags,
                download_forced,
            });
        }
    }
    Ok(MusicQueue {
        entries,
        artists,
        albums,
    })
}

/// Lidarr's `TrackedDownloadState` names: the shows' `failedPending` and
/// `failed` are its `downloadFailedPending` and `downloadFailed`.
fn lidarr_state(state: &str) -> &str {
    match state {
        "failedPending" => "downloadFailedPending",
        "failed" => "downloadFailed",
        other => other,
    }
}

/// What a read includes besides the items.
struct Included {
    artists: HashMap<i32, Value>,
    albums: bool,
}

impl Included {
    async fn of(
        api: &ApiState,
        queue: &MusicQueue,
        artists: bool,
        albums: bool,
    ) -> Result<Self, ApiError> {
        Ok(Self {
            artists: if artists {
                queue.artists.resources(api).await?
            } else {
                HashMap::new()
            },
            albums,
        })
    }
}

/// Lidarr's `QueueResourceMapper.ToResource`: the formats scored in the
/// artist's profile, the tracks of the album's monitored release; null
/// fields left out, as Lidarr writes them. No track has a file yet.
fn resources(
    entries: &[&Entry],
    queue: &MusicQueue,
    included: &Included,
    covers: &Covers,
) -> Vec<Value> {
    let mut resources = Vec::with_capacity(entries.len());
    for entry in entries {
        let (custom_formats, custom_format_score) = match entry.artist_id {
            Some(id) => {
                let (formats, score) = queue.artists.formats(
                    id,
                    &entry.release_title,
                    entry.size,
                    entry.indexer_flags,
                );
                (Some(formats), score)
            }
            None => (None, 0),
        };
        let album = entry.album_id.and_then(|id| queue.albums.get(&id));
        let mut monitored = album
            .into_iter()
            .flat_map(|album| album.releases.iter())
            .filter(|release| release.monitored);
        let track_count = match (monitored.next(), monitored.next()) {
            (Some(release), None) => release.track_count,
            _ => 0,
        };
        let time_left = entry
            .time_left_ms
            .and_then(|ms| u64::try_from(ms).ok())
            .map(|ms| denkeeper_api::time_span(std::time::Duration::from_millis(ms)));
        let resource = json!({
            "id": entry.id,
            "artistId": entry.artist_id,
            "albumId": entry.album_id,
            "artist": entry.artist_id.and_then(|id| included.artists.get(&id)),
            "album": album
                .filter(|_| included.albums)
                .map(|album| album_resource(album, false, covers)),
            "quality": quality_json(&entry.quality),
            "customFormats": custom_formats,
            "customFormatScore": custom_format_score,
            "size": entry.size as f64,
            "title": entry.title,
            "sizeleft": entry.size_left as f64,
            "timeleft": time_left,
            "estimatedCompletionTime": entry.estimated,
            "added": entry.added,
            "status": entry.status,
            "trackedDownloadStatus": entry.tracked_status,
            "trackedDownloadState": lidarr_state(&entry.tracked_state),
            "statusMessages": entry
                .messages
                .iter()
                .map(|message| json!({"title": message.title, "messages": message.messages}))
                .collect::<Vec<_>>(),
            "errorMessage": entry.error_message,
            "downloadId": entry.download_id,
            "protocol": entry.protocol,
            "downloadClient": entry.download_client,
            "downloadClientHasPostImportCategory": entry.post_import_category,
            "indexer": entry.indexer,
            "outputPath": entry.output_path,
            "trackFileCount": track_count,
            "trackHasFileCount": 0,
            "downloadForced": entry.download_forced,
        });
        resources.push(without_nulls(resource));
    }
    resources
}

/// The protocol Lidarr's filter compares with: its class names
/// (`UsenetDownloadProtocol`) or the spec's (`usenet`).
fn protocol_filter(text: &str) -> &str {
    if text.eq_ignore_ascii_case("UsenetDownloadProtocol") || text.eq_ignore_ascii_case("usenet") {
        "usenet"
    } else if text.eq_ignore_ascii_case("TorrentDownloadProtocol")
        || text.eq_ignore_ascii_case("torrent")
    {
        "torrent"
    } else {
        text
    }
}

/// `GET /api/v1/queue`: paged, filtered and sorted as Lidarr.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let sort_key = query
        .text("sortKey")
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .unwrap_or("timeleft")
        .to_owned();
    // Lidarr's `PagingResource`: descending when the request names none.
    let ascending = query
        .text("sortDirection")
        .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("ascending"));
    let include_unknown = query.bool("includeUnknownArtistItems", false)?;
    let include_artist = query.bool("includeArtist", false)?;
    let include_album = query.bool("includeAlbum", false)?;
    let artist_ids = query.ints("artistIds")?;
    let protocol = query
        .text("protocol")
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(protocol_filter);
    let qualities = query.ints("quality")?;

    let queue = music_queue(&api).await?;
    let mut selected: Vec<&Entry> = queue
        .entries
        .iter()
        .filter(|entry| {
            (include_unknown || entry.artist_id.is_some())
                && (artist_ids.is_empty()
                    || entry.artist_id.is_some_and(|id| artist_ids.contains(&id)))
                && protocol.is_none_or(|protocol| protocol == entry.protocol)
                && (qualities.is_empty() || qualities.contains(&entry.quality.quality.id))
        })
        .collect();
    selected.sort_by(|a, b| {
        let primary = compare(&sort_key, a, b, &queue);
        let primary = if ascending {
            primary
        } else {
            primary.reverse()
        };
        primary.then_with(|| b.progress().total_cmp(&a.progress()))
    });

    let total = i32::try_from(selected.len()).unwrap_or(i32::MAX);
    let at = |page: i32| {
        let start = usize::try_from((page - 1).saturating_mul(page_size)).unwrap_or(usize::MAX);
        let end = start.saturating_add(usize::try_from(page_size).unwrap_or(usize::MAX));
        selected
            .get(start.min(selected.len())..end.min(selected.len()))
            .unwrap_or_default()
            .to_vec()
    };
    let mut page = page;
    let mut on_page = at(page);
    // Lidarr's fallback divides whole numbers before its ceiling.
    if on_page.is_empty() && page > 1 {
        page = (total / page_size).max(1);
        on_page = at(page);
    }
    let included = Included::of(&api, &queue, include_artist, include_album).await?;
    Ok(Json(PagingResource {
        page,
        page_size,
        sort_key: Some(sort_key),
        sort_direction: if ascending { "ascending" } else { "descending" }.to_owned(),
        total_records: total,
        records: resources(&on_page, &queue, &included, &Covers::of(&api)),
    }))
}

/// Lidarr's `GetQueue` orderings. Its `album` key orders by the album
/// object, which .NET can't compare: here it keeps the order.
fn compare(key: &str, a: &Entry, b: &Entry, queue: &MusicQueue) -> Ordering {
    let text =
        |a: Option<&str>, b: Option<&str>| a.map(str::to_lowercase).cmp(&b.map(str::to_lowercase));
    let nulls_last = |a: Option<i64>, b: Option<i64>| match (a, b) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    let album = |entry: &Entry| entry.album_id.and_then(|id| queue.albums.get(&id));
    let sort_name = |entry: &Entry| {
        entry
            .artist_id
            .and_then(|id| queue.artists.sort_name(id))
            .unwrap_or(entry.title.as_str())
            .to_owned()
    };
    match key {
        "estimatedCompletionTime" => nulls_last(
            a.estimated.map(|time| time.timestamp_millis()),
            b.estimated.map(|time| time.timestamp_millis()),
        ),
        "added" => nulls_last(
            a.added.map(|time| time.timestamp_millis()),
            b.added.map(|time| time.timestamp_millis()),
        ),
        // Lidarr's protocol names order torrent before usenet, as here.
        "protocol" => a.protocol.cmp(&b.protocol),
        "indexer" => text(a.indexer.as_deref(), b.indexer.as_deref()),
        "downloadClient" => text(Some(&a.download_client), Some(&b.download_client)),
        "quality" => quality_weight(&a.quality).cmp(&quality_weight(&b.quality)),
        "status" => text(Some(&a.status), Some(&b.status)),
        "artists.sortName" => text(Some(&sort_name(a)), Some(&sort_name(b))),
        "title" => a.title.cmp(&b.title),
        "albums.title" => text(
            Some(album(a).map_or("", |album| album.title.as_str())),
            Some(album(b).map_or("", |album| album.title.as_str())),
        ),
        "albums.releaseDate" => {
            let date = |entry: &Entry| album(entry).and_then(|album| album.release_date);
            date(a)
                .unwrap_or(NaiveDate::MIN)
                .cmp(&date(b).unwrap_or(NaiveDate::MIN))
        }
        "size" => a.size.cmp(&b.size),
        // Lidarr's own expression, odd as it is.
        "progress" => {
            let progress = |entry: &Entry| {
                100.0 - (entry.size_left as f64 / (entry.size as f64 * 100.0).max(1.0))
            };
            progress(a).total_cmp(&progress(b))
        }
        "album" => Ordering::Equal,
        // `timeleft` and any other key.
        _ => nulls_last(a.time_left_ms, b.time_left_ms),
    }
}

/// `GET /api/v1/queue/status`: counts for the UI's badge.
pub async fn status(
    State(api): State<ApiState>,
) -> Result<Json<denkeeper_api::QueueStatusResource>, ApiError> {
    let queue = music_queue(&api).await?;
    let entries = &queue.entries;
    let count = |known: Option<bool>| {
        let matching = entries
            .iter()
            .filter(|entry| known.is_none_or(|known| entry.artist_id.is_some() == known))
            .count();
        i32::try_from(matching).unwrap_or(i32::MAX)
    };
    let any = |known: bool, status: &str| {
        entries
            .iter()
            .any(|entry| entry.artist_id.is_some() == known && entry.tracked_status == status)
    };
    Ok(Json(denkeeper_api::QueueStatusResource {
        id: 0,
        total_count: count(None),
        count: count(Some(true)),
        unknown_count: count(Some(false)),
        errors: any(true, "error"),
        warnings: any(true, "warning"),
        unknown_errors: any(false, "error"),
        unknown_warnings: any(false, "warning"),
    }))
}

/// `GET /api/v1/queue/details`: the whole queue, an artist's part or
/// some albums' part; albums included unless asked not to.
pub async fn details(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let artist_id = query.int("artistId")?;
    let album_ids = query.ints("albumIds")?;
    let include_artist = query.bool("includeArtist", false)?;
    let include_album = query.bool("includeAlbum", true)?;
    let queue = music_queue(&api).await?;
    let selected: Vec<&Entry> = queue
        .entries
        .iter()
        .filter(|entry| match artist_id {
            Some(id) => entry.artist_id == Some(id),
            None => {
                album_ids.is_empty() || entry.album_id.is_some_and(|id| album_ids.contains(&id))
            }
        })
        .collect();
    let included = Included::of(&api, &queue, include_artist, include_album).await?;
    Ok(Json(resources(
        &selected,
        &queue,
        &included,
        &Covers::of(&api),
    )))
}
