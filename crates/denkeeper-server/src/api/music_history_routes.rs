//! Lidarr's `/api/v1/history` and `/api/v1/blocklist` (D177): the music's
//! history paged, since a date and per artist or album, and its
//! blocklist paged and removed, each row with its custom formats in its
//! artist's profile. Ported from Lidarr's `HistoryController`,
//! `HistoryResource`, `BlocklistController` and `BlocklistResource`
//! (GPLv3, Copyright Team Lidarr).

use std::collections::HashMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use denkeeper_api::PagingResource;
use denkeeper_db::music::{
    self, AlbumSelection, ArtistView, MusicBlocklistRow, MusicBlocklistSort, MusicHistoryFilter,
    MusicHistoryRow, MusicHistorySort, TrackFileRow, TrackSelection,
};
use denkeeper_db::profiles;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::music_profiles::music_quality_model;
use denkeeper_profiles::quality_profile::QualityProfile;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::album_routes::{album_resource, track_resource, without_nulls};
use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::{ArtistContext, Covers, resource as artist_json};
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::downloads::music_failed::{
    FailedMusicDownload, album_ids_of, grabbed_history, mark_music_failed,
};
use crate::music_search::music_decision::{recorded_formats, track_file_formats};
use crate::music_search::music_grab::music_flag_bits;
use crate::music_search::music_release_search::{music_profile, stored_music_quality};

/// Lidarr's `EntityHistoryEventType` names by number, without Unknown.
const EVENT_TYPES: [&str; 10] = [
    "grabbed",
    "artistFolderImported",
    "trackFileImported",
    "downloadFailed",
    "trackFileDeleted",
    "trackFileRenamed",
    "albumImportIncomplete",
    "downloadImported",
    "trackFileRetagged",
    "downloadIgnored",
];

fn event_name(number: i32) -> Option<&'static str> {
    usize::try_from(number)
        .ok()
        .and_then(|number| number.checked_sub(1))
        .and_then(|index| EVENT_TYPES.get(index).copied())
}

/// What rows of several artists are shown with: each artist, its profile
/// in the shared shape, and the music's custom formats.
pub(crate) struct RecordedArtists {
    artists: HashMap<i32, (ArtistView, Option<QualityProfile>)>,
    formats: Vec<CustomFormat>,
}

impl RecordedArtists {
    pub(crate) async fn load(api: &ApiState, ids: &[i32]) -> Result<Self, ApiError> {
        let profiles = music::music_quality_profiles(&api.pool).await?;
        let definitions = music::music_quality_definitions(&api.pool).await?;
        // Only these artists, not every one with its statistics (D181).
        let artists = music::artist_views_of(&api.pool, ids)
            .await?
            .into_iter()
            .map(|artist| {
                let profile = profiles
                    .iter()
                    .find(|profile| profile.id == artist.quality_profile_id)
                    .map(|profile| music_profile(profile, &definitions));
                (artist.id, (artist, profile))
            })
            .collect();
        Ok(Self {
            artists,
            formats: profiles::formats_in(&api.pool, Library::Music).await?,
        })
    }

    /// The formats (`{id, name}`) and their score for a recorded release
    /// of `artist_id`; none for an artist or profile that is gone.
    pub(crate) fn formats(
        &self,
        artist_id: i32,
        title: &str,
        size: i64,
        flags: i32,
    ) -> (Vec<Value>, i32) {
        let Some((_, Some(profile))) = self.artists.get(&artist_id) else {
            return (Vec::new(), 0);
        };
        let (formats, score) = recorded_formats(profile, &self.formats, title, size, flags);
        (
            formats
                .into_iter()
                .map(|(id, name)| json!({"id": id, "name": name}))
                .collect(),
            score,
        )
    }

    /// Lidarr's track file resource's formats (`{id, name}`), their
    /// score and `QualityCutoffNotMet` in the artist's profile; none and
    /// false for an artist or profile that is gone.
    pub(crate) fn track_file_formats(
        &self,
        artist_id: i32,
        file: &TrackFileRow,
    ) -> (Vec<Value>, i32, bool) {
        let Some((_, Some(profile))) = self.artists.get(&artist_id) else {
            return (Vec::new(), 0, false);
        };
        let (formats, score) = track_file_formats(profile, &self.formats, file);
        let quality = stored_music_quality(
            file.quality_id,
            file.revision_version,
            file.revision_real,
            file.revision_is_repack,
        );
        (
            formats
                .into_iter()
                .map(|(id, name)| json!({"id": id, "name": name}))
                .collect(),
            score,
            profile.quality_cutoff_not_met(&music_quality_model(&quality), None),
        )
    }

    /// Whether the artist is still in the library.
    pub(crate) fn knows(&self, artist_id: i32) -> bool {
        self.artists.contains_key(&artist_id)
    }

    /// The artist's tags; none for an artist that is gone.
    pub(crate) fn tags(&self, artist_id: i32) -> &[i32] {
        self.artists
            .get(&artist_id)
            .map_or(&[], |(artist, _)| artist.tags.as_slice())
    }

    pub(crate) fn sort_name(&self, artist_id: i32) -> Option<&str> {
        self.artists
            .get(&artist_id)
            .map(|(artist, _)| artist.sort_name.as_str())
    }

    pub(crate) fn profile(&self, artist_id: i32) -> Option<&QualityProfile> {
        self.artists
            .get(&artist_id)
            .and_then(|(_, profile)| profile.as_ref())
    }

    /// The artists as resources, by id.
    pub(crate) async fn resources(&self, api: &ApiState) -> Result<HashMap<i32, Value>, ApiError> {
        let ids: Vec<i32> = self.artists.keys().copied().collect();
        let context = ArtistContext::load_for(api, &ids).await?;
        Ok(self
            .artists
            .iter()
            .map(|(id, (artist, _))| (*id, artist_json(artist, &context)))
            .collect())
    }
}

fn quality_json(quality_id: i32, version: i16, real: i16, is_repack: bool) -> Value {
    let quality = stored_music_quality(quality_id, version, real, is_repack);
    json!({
        "quality": {"id": quality.quality.id, "name": quality.quality.name},
        "revision": {
            "version": quality.revision.version,
            "real": quality.revision.real,
            "isRepack": quality.revision.is_repack,
        },
    })
}

/// Which related resources a history read includes.
#[derive(Debug, Clone, Copy, Default)]
struct Includes {
    artist: bool,
    album: bool,
    track: bool,
}

impl Includes {
    fn of(query: &Query) -> Result<Self, ApiError> {
        Ok(Self {
            artist: query.bool("includeArtist", false)?,
            album: query.bool("includeAlbum", false)?,
            track: query.bool("includeTrack", false)?,
        })
    }
}

/// One event type by name or number, as ASP.NET binds an enum.
fn event_type(query: &Query) -> Result<Option<String>, ApiError> {
    let Some(text) = query
        .text("eventType")
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return Ok(None);
    };
    let found = match text.parse::<i32>() {
        Ok(number) => event_name(number),
        Err(_) => EVENT_TYPES
            .iter()
            .copied()
            .find(|name| name.eq_ignore_ascii_case(text)),
    };
    found.map(|name| Some(name.to_owned())).ok_or_else(|| {
        ApiError::BadRequest(format!("The value '{text}' is not valid for eventType."))
    })
}

fn paging(query: &Query) -> Result<(i32, i32, bool), ApiError> {
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let ascending = query
        .text("sortDirection")
        .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("ascending"));
    Ok((page, page_size, ascending))
}

/// `GET /api/v1/history`: paged, newest first by default. Sorts by
/// Lidarr's sortable columns (`date`, `artists.sortName`,
/// `albums.title`); any other key is the date.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let (page, page_size, ascending) = paging(&query)?;
    let key = query.text("sortKey").map(str::trim).unwrap_or_default();
    let (sort, sort_key) = [
        ("date", MusicHistorySort::Date),
        ("artists.sortName", MusicHistorySort::ArtistSortName),
        ("albums.title", MusicHistorySort::AlbumTitle),
    ]
    .into_iter()
    .find(|(name, _)| name.eq_ignore_ascii_case(key))
    .map_or((MusicHistorySort::Date, "date"), |(name, sort)| {
        (sort, name)
    });
    let filter = MusicHistoryFilter {
        event_types: query
            .ints("eventType")?
            .into_iter()
            .filter_map(event_name)
            .map(str::to_owned)
            .collect(),
        album_id: query.int("albumId")?,
        download_id: query
            .text("downloadId")
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned),
        artist_ids: query.ints("artistIds")?,
        qualities: query.ints("quality")?,
    };
    let total = music::music_history_count(&api.pool, &filter).await?;
    let rows = music::music_history_page(
        &api.pool,
        &filter,
        sort,
        ascending,
        i64::from(page_size),
        i64::from(page - 1) * i64::from(page_size),
    )
    .await?;
    Ok(Json(PagingResource {
        page,
        page_size,
        sort_key: Some(sort_key.to_owned()),
        sort_direction: if ascending { "ascending" } else { "descending" }.to_owned(),
        total_records: i32::try_from(total).unwrap_or(i32::MAX),
        records: history_resources(&api, rows, Includes::of(&query)?).await?,
    }))
}

/// `GET /api/v1/history/since`: everything since `date`, oldest first.
pub async fn since(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let date = query
        .text("date")
        .ok_or_else(|| ApiError::BadRequest("date is missing".to_owned()))?;
    let date: DateTime<Utc> = DateTime::parse_from_rfc3339(date.trim())
        .map(|date| date.with_timezone(&Utc))
        .map_err(|_| ApiError::BadRequest(format!("The value '{date}' is not valid for date.")))?;
    let event = event_type(&query)?;
    let rows = music::music_history_since(&api.pool, date, event.as_deref()).await?;
    Ok(Json(
        history_resources(&api, rows, Includes::of(&query)?).await?,
    ))
}

/// `GET /api/v1/history/artist`: an artist's history, or one of its
/// albums', newest first; 404 for an unknown artist.
pub async fn artist(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let artist_id = query.int("artistId")?.unwrap_or(0);
    if music::artist_judge_row(&api.pool, artist_id)
        .await?
        .is_none()
    {
        return Err(ApiError::NotFound);
    }
    let event = event_type(&query)?;
    let rows = match query.int("albumId")? {
        Some(album_id) => music::album_history_of(&api.pool, album_id, event.as_deref()).await?,
        None => music::music_history_of(&api.pool, artist_id, event.as_deref()).await?,
    };
    Ok(Json(
        history_resources(&api, rows, Includes::of(&query)?).await?,
    ))
}

/// Lidarr's `MapToResource`: the row with its formats scored in its
/// artist's profile and `qualityCutoffNotMet`; the artist, album and
/// track when asked for. Null fields are left out, as Lidarr writes them.
async fn history_resources(
    api: &ApiState,
    rows: Vec<MusicHistoryRow>,
    include: Includes,
) -> Result<Vec<Value>, ApiError> {
    let artist_ids: Vec<i32> = rows.iter().map(|row| row.artist_id).collect();
    let artists = RecordedArtists::load(api, &artist_ids).await?;
    let artist_resources = if include.artist {
        artists.resources(api).await?
    } else {
        HashMap::new()
    };
    let albums: HashMap<i32, Value> = if include.album {
        let ids: Vec<i32> = rows.iter().filter_map(|row| row.album_id).collect();
        let covers = Covers::of(api);
        music::album_views(
            &api.pool,
            &AlbumSelection {
                album_ids: Some(ids),
                ..AlbumSelection::default()
            },
        )
        .await?
        .iter()
        .map(|album| (album.id, album_resource(album, false, &covers)))
        .collect()
    } else {
        HashMap::new()
    };
    let tracks: HashMap<i32, Value> = if include.track {
        let ids: Vec<i32> = rows.iter().filter_map(|row| row.track_id).collect();
        music::track_views(&api.pool, &TrackSelection::Ids(ids))
            .await?
            .iter()
            .map(|track| (track.id, track_resource(track)))
            .collect()
    } else {
        HashMap::new()
    };
    Ok(rows
        .into_iter()
        .map(|row| {
            let size = row.data["size"]
                .as_str()
                .and_then(|size| size.parse().ok())
                .unwrap_or(0);
            let flags = row.data["indexerFlags"].as_str().map_or(0, music_flag_bits);
            let (custom_formats, custom_format_score) =
                artists.formats(row.artist_id, &row.source_title, size, flags);
            let quality = stored_music_quality(
                row.quality_id,
                row.revision_version,
                row.revision_real,
                row.revision_is_repack,
            );
            let cutoff_not_met = artists.profile(row.artist_id).is_some_and(|profile| {
                profile.quality_cutoff_not_met(&music_quality_model(&quality), None)
            });
            without_nulls(json!({
                "id": row.id,
                "albumId": row.album_id.unwrap_or(0),
                "artistId": row.artist_id,
                "trackId": row.track_id.unwrap_or(0),
                "sourceTitle": row.source_title,
                "quality": quality_json(
                    row.quality_id,
                    row.revision_version,
                    row.revision_real,
                    row.revision_is_repack,
                ),
                "customFormats": custom_formats,
                "customFormatScore": custom_format_score,
                "qualityCutoffNotMet": cutoff_not_met,
                "date": row.date,
                "downloadId": row.download_id,
                "eventType": row.event_type,
                "data": row.data,
                "album": row.album_id.and_then(|id| albums.get(&id).cloned()),
                "artist": artist_resources.get(&row.artist_id).cloned(),
                "track": row.track_id.and_then(|id| tracks.get(&id).cloned()),
            }))
        })
        .collect())
}

/// `GET /api/v1/blocklist`: paged, newest first by default, each row
/// with its artist. Sorts by Lidarr's sortable columns (`date`,
/// `artists.sortName`, `sourceTitle`, `indexer`); any other key is the
/// date.
pub async fn blocklist(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let (page, page_size, ascending) = paging(&query)?;
    let key = query.text("sortKey").map(str::trim).unwrap_or_default();
    let (sort, sort_key) = [
        ("date", MusicBlocklistSort::Date),
        ("artists.sortName", MusicBlocklistSort::ArtistSortName),
        ("sourceTitle", MusicBlocklistSort::SourceTitle),
        ("indexer", MusicBlocklistSort::Indexer),
    ]
    .into_iter()
    .find(|(name, _)| name.eq_ignore_ascii_case(key))
    .map_or((MusicBlocklistSort::Date, "date"), |(name, sort)| {
        (sort, name)
    });
    let total = music::music_blocklist_count(&api.pool).await?;
    let rows = music::music_blocklist_page(
        &api.pool,
        sort,
        ascending,
        i64::from(page_size),
        i64::from(page - 1) * i64::from(page_size),
    )
    .await?;
    Ok(Json(PagingResource {
        page,
        page_size,
        sort_key: Some(sort_key.to_owned()),
        sort_direction: if ascending { "ascending" } else { "descending" }.to_owned(),
        total_records: i32::try_from(total).unwrap_or(i32::MAX),
        records: blocklist_resources(&api, rows).await?,
    }))
}

/// Lidarr's `BlocklistResource`: the row, its formats, its artist.
async fn blocklist_resources(
    api: &ApiState,
    rows: Vec<MusicBlocklistRow>,
) -> Result<Vec<Value>, ApiError> {
    let artist_ids: Vec<i32> = rows.iter().map(|row| row.artist_id).collect();
    let artists = RecordedArtists::load(api, &artist_ids).await?;
    let resources = artists.resources(api).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let (custom_formats, _) = artists.formats(
                row.artist_id,
                &row.source_title,
                row.size.unwrap_or(0),
                row.indexer_flags,
            );
            without_nulls(json!({
                "id": row.id,
                "artistId": row.artist_id,
                "albumIds": row.album_ids,
                "sourceTitle": row.source_title,
                "quality": quality_json(
                    row.quality_id,
                    row.revision_version,
                    row.revision_real,
                    row.revision_is_repack,
                ),
                "customFormats": custom_formats,
                "date": row.date,
                "protocol": row.protocol,
                "indexer": row.indexer,
                "message": row.message,
                "artist": resources.get(&row.artist_id).cloned(),
            }))
        })
        .collect())
}

/// `DELETE /api/v1/blocklist/{id}`: 200; an unknown id is ignored, as
/// Lidarr.
pub async fn delete_blocklisted(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<(), ApiError> {
    music::delete_music_blocklist(&api.pool, &[id]).await?;
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct BulkBody {
    ids: Vec<i32>,
}

/// `DELETE /api/v1/blocklist/bulk` with `{ids}`: 200 with `{}`.
pub async fn delete_blocklisted_bulk(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let posted: Value = read_body(&headers, &body, "blocklist")?;
    let request: BulkBody = denkeeper_api::case_insensitive::from_value(posted)
        .map_err(|error| ApiError::BadRequest(error.to_string()))?;
    music::delete_music_blocklist(&api.pool, &request.ids).await?;
    Ok(Json(json!({})))
}

/// `POST /api/v1/history/failed/{id}` (Lidarr's `MarkAsFailed(historyId)`):
/// the release blocklisted, a `downloadFailed` row per album, and a
/// search for a replacement when the settings say so. A row with a
/// download id fails every album grabbed under it, the row's own first;
/// a download of it still in the queue leaves it as failed but stays in
/// its client. 200 with `{}`; 404 for an unknown id.
pub async fn mark_failed(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let event = music::music_history_entry(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let (album_ids, failed_row) = match event
        .download_id
        .as_deref()
        .filter(|download_id| !download_id.trim().is_empty())
    {
        None => (event.album_id.into_iter().collect(), None),
        Some(download_id) => {
            let mut events = Vec::new();
            if event.event_type == "grabbed" {
                events.push(event.clone());
            }
            let (grabs, _) = grabbed_history(&api.pool, download_id).await?;
            events.extend(grabs.into_iter().filter(|grab| grab.id != event.id));
            let failed_row = denkeeper_db::downloads::music_queue_downloads(&api.pool)
                .await?
                .into_iter()
                .find(|row| row.view.download_id.eq_ignore_ascii_case(download_id))
                .map(|row| row.id);
            (album_ids_of(&events), failed_row)
        }
    };
    mark_music_failed(
        &api.pool,
        &FailedMusicDownload {
            event: &event,
            album_ids,
            tracked: None,
            failed_row,
            message: "Manually marked as failed".to_owned(),
            skip_redownload: false,
            remove_from_client: false,
        },
    )
    .await?;
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_types_are_lidarrs_numbers() {
        assert_eq!(event_name(1), Some("grabbed"));
        assert_eq!(event_name(8), Some("downloadImported"));
        assert_eq!(event_name(10), Some("downloadIgnored"));
        assert_eq!(event_name(0), None);
        assert_eq!(event_name(11), None);
    }
}
