//! Lidarr's `/api/v1/release` (`ReleaseController`; D177): an album's or
//! an artist's interactive search, or the RSS feeds' decisions, best
//! first, each kept 30 minutes; and grabbing one of them. Ported from Lidarr's
//! `ReleaseController`, `ReleaseControllerBase` and `ReleaseResource`
//! (GPLv3, Copyright Team Lidarr).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use chrono::Utc;
use denkeeper_api::ValidationFailure;
use denkeeper_db::music;
use denkeeper_indexers::DownloadProtocol;
use denkeeper_matching::find_music::get_albums;
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use denkeeper_profiles::music_profiles::music_default_profile;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::query::Query;
use crate::music_search::music_decision::MusicDecision;
use crate::music_search::music_grab::{MusicGrabRequest, grab_music, is_recent_album};
use crate::music_search::music_release_search::{
    MusicSearchError, MusicTarget, interactive_music_search, load_artist, music_rss_decisions,
};
use crate::search::grab::{GrabError, ReleaseSource};

/// Searches for `albumId`, else `artistId`; with neither, Lidarr's
/// `GetRss`. A missing album or artist is a 400 with Lidarr's message,
/// as the movies' (Lidarr answers 500 with it).
pub async fn search(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let target = match (query.int("albumId")?, query.int("artistId")?) {
        (Some(album_id), _) => Some(MusicTarget::Album(album_id)),
        (None, Some(artist_id)) => Some(MusicTarget::Artist(artist_id)),
        (None, None) => None,
    };
    let decisions = match target {
        Some(target) => match interactive_music_search(&api.pool, target).await {
            Ok(decisions) => decisions,
            Err(MusicSearchError::Failed(message)) => return Err(ApiError::BadRequest(message)),
            Err(MusicSearchError::Database(error)) => return Err(error.into()),
        },
        None => music_rss_decisions(&api.pool).await?,
    };
    api.releases.store_music(&decisions).await;
    let resources = decisions
        .iter()
        .enumerate()
        .map(|(weight, decision)| resource(decision, i32::try_from(weight).unwrap_or(i32::MAX)))
        .collect();
    Ok(Json(resources))
}

/// What a grab reads of the posted `ReleaseResource`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GrabBody {
    guid: Option<String>,
    indexer_id: i32,
    artist_id: Option<i32>,
    album_id: Option<i32>,
    download_client_id: Option<i32>,
}

/// Lidarr's `DownloadRelease`: grabs a release a search found in the last
/// 30 minutes. A release of no artist takes the posted `albumId` (its
/// artist and that album) or `artistId` (the albums its title names); an
/// artist's release without albums the ones its title names, else the
/// posted album. 200 echoes the request.
pub async fn grab(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let posted: Value = read_body(&headers, &body, "release")?;
    let request: GrabBody = denkeeper_api::case_insensitive::from_value(posted.clone())
        .map_err(|error| ApiError::BadRequest(error.to_string()))?;
    let guid = request
        .guid
        .as_deref()
        .filter(|guid| !guid.trim().is_empty());
    let mut failures = Vec::new();
    if request.indexer_id <= 0 {
        failures.push(ValidationFailure::rule(
            "IndexerId",
            "GreaterThanValidator",
            "'Indexer Id' must be greater than '0'.".to_owned(),
            json!(request.indexer_id),
        ));
    }
    if guid.is_none() {
        failures.push(ValidationFailure::not_blank("Guid", json!(request.guid)));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let Some(mut decision) = api
        .releases
        .find_music(request.indexer_id, guid.unwrap_or_default())
        .await
    else {
        tracing::debug!("release not in the cache; the 30 minutes probably passed");
        return Err(ApiError::Missing(
            "Couldn't find requested release in cache, try searching again".to_owned(),
        ));
    };
    let artist_id = match (decision.artist_id, request.album_id, request.artist_id) {
        (Some(artist_id), _, _) => artist_id,
        (None, Some(album_id), _) => {
            let artist_id = album_artist(&api.pool, album_id).await?;
            decision.album_ids = vec![album_id];
            artist_id
        }
        (None, None, Some(artist_id)) => {
            decision.album_ids.clear();
            artist_id
        }
        (None, None, None) => {
            return Err(ApiError::Missing(
                "Unable to find matching artist and albums".to_owned(),
            ));
        }
    };
    let Some(artist) = load_artist(&api.pool, artist_id).await? else {
        return Err(ApiError::Missing(format!(
            "Artist with ID {artist_id} does not exist"
        )));
    };
    if decision.album_ids.is_empty() {
        let albums: Vec<_> = artist
            .albums
            .iter()
            .map(|album| album.identity.clone())
            .collect();
        decision.album_ids = decision.parsed.as_ref().map_or_else(Vec::new, |parsed| {
            get_albums(parsed, &artist.identity, &albums, None)
                .into_iter()
                .map(|album| album.id)
                .collect()
        });
        // Only for a release the search had mapped to the artist.
        if decision.album_ids.is_empty()
            && decision.artist_id.is_some()
            && let Some(album_id) = request.album_id
        {
            album_artist(&api.pool, album_id).await?;
            decision.album_ids = vec![album_id];
        }
    }
    if decision.album_ids.is_empty() {
        return Err(ApiError::Missing(
            "Unable to parse albums in the release".to_owned(),
        ));
    }
    // Local albums (D198) are never grabbed for.
    for album_id in &decision.album_ids {
        if music::is_local_album(&api.pool, *album_id).await? {
            return Err(ApiError::Missing(format!(
                "Album with ID {album_id} is a local album: there's nothing to grab for it"
            )));
        }
    }
    decision.artist_id = Some(artist_id);
    let release_dates: Vec<_> = artist
        .albums
        .iter()
        .filter(|album| decision.album_ids.contains(&album.identity.id))
        .map(|album| album.identity.release_date)
        .collect();
    let grab_request = MusicGrabRequest {
        album_ids: decision.album_ids.clone(),
        decision,
        artist_id,
        download_client_id: request.download_client_id,
        artist_tags: artist.row.tags,
        recent: is_recent_album(&release_dates, Utc::now().date_naive()),
        source: ReleaseSource::InteractiveSearch,
    };
    match grab_music(&api.pool, &grab_request).await {
        Ok(_) => Ok(Json(posted)),
        Err(GrabError::Release(message) | GrabError::Gone(message)) => {
            tracing::error!(%message, "getting release from indexer failed");
            Err(ApiError::Conflict(
                "Getting release from indexer failed".to_owned(),
            ))
        }
        Err(GrabError::Client(message)) => Err(ApiError::Unavailable(message)),
        Err(GrabError::Planned) => Err(ApiError::Conflict(GrabError::Planned.to_string())),
        Err(GrabError::Database(error)) => Err(error.into()),
    }
}

/// The artist of a posted album; a missing album is a 404.
async fn album_artist(pool: &denkeeper_db::sqlx::PgPool, album_id: i32) -> Result<i32, ApiError> {
    music::album_artist(pool, album_id)
        .await?
        .ok_or_else(|| ApiError::Missing(format!("Album with ID {album_id} does not exist")))
}

/// Lidarr's `QualityWeight`: the quality's place in its default profile
/// (`GetDefaultProfile("")`, whatever the artist's) times 100, plus the
/// revision.
pub(crate) fn quality_weight(quality: &MusicQualityModel) -> i32 {
    let profile = music_default_profile("", MusicQuality::UNKNOWN, &[]);
    let id = quality.quality.id;
    let index = profile
        .items
        .iter()
        .position(|item| {
            item.quality == Some(id)
                || (item.id > 0 && item.id == id)
                || item.items.iter().any(|member| member.quality == Some(id))
        })
        .map_or(0, |index| i32::try_from(index).unwrap_or(i32::MAX));
    index * 100 + quality.revision.real * 10 + quality.revision.version
}

pub(crate) fn quality_json(quality: &MusicQualityModel) -> Value {
    json!({
        "quality": {"id": quality.quality.id, "name": quality.quality.name},
        "revision": {
            "version": quality.revision.version,
            "real": quality.revision.real,
            "isRepack": quality.revision.is_repack,
        },
    })
}

/// Lidarr's `ToResource` and `MapDecision`: `releaseWeight` is the place
/// in the prioritized list. The artist and album ids are only sent with a
/// pushed release, so they're left out.
pub(crate) fn resource(decision: &MusicDecision, weight: i32) -> Value {
    let release = &decision.release;
    let age = Utc::now() - release.publish_date;
    let parsed = decision.parsed.as_ref();
    let torrent = release.protocol == DownloadProtocol::Torrent;
    let seeders = torrent.then_some(release.seeders).flatten();
    let leechers = torrent
        .then(|| release.peers.zip(release.seeders))
        .flatten()
        .map(|(peers, seeders)| peers - seeders);
    #[expect(clippy::cast_precision_loss, reason = "seconds of a release's age")]
    let seconds = age.num_seconds() as f64;
    json!({
        "id": 0,
        "guid": release.guid,
        "quality": quality_json(&decision.quality),
        "qualityWeight": quality_weight(&decision.quality),
        "age": i32::try_from(age.num_days()).unwrap_or(i32::MAX),
        "ageHours": seconds / 3600.0,
        "ageMinutes": seconds / 60.0,
        "size": release.size,
        "indexerId": decision.source.id,
        "indexer": decision.source.name,
        "releaseGroup": parsed.and_then(|parsed| parsed.release_group.clone()),
        "subGroup": Value::Null,
        "releaseHash": Value::Null,
        "title": release.title,
        "discography": parsed.is_some_and(|parsed| parsed.discography),
        "sceneSource": false,
        "airDate": Value::Null,
        "artistName": parsed.map(|parsed| parsed.artist_name.clone()),
        "albumTitle": parsed.map(|parsed| parsed.album_title.clone()),
        "approved": decision.approved(),
        "temporarilyRejected": decision.temporarily_rejected(),
        "rejected": !decision.rejections.is_empty(),
        "rejections": decision
            .rejections
            .iter()
            .map(|rejection| rejection.message.clone())
            .collect::<Vec<_>>(),
        "publishDate": release.publish_date,
        "commentUrl": release.comment_url,
        "downloadUrl": release.download_url,
        "infoUrl": release.info_url,
        "downloadAllowed": decision.download_allowed,
        "releaseWeight": weight,
        "customFormats": decision
            .custom_formats
            .iter()
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect::<Vec<_>>(),
        "customFormatScore": decision.custom_format_score,
        "magnetUrl": if torrent { json!(release.magnet_url) } else { Value::Null },
        "infoHash": if torrent { json!(release.info_hash) } else { Value::Null },
        "seeders": seeders,
        "leechers": leechers,
        "protocol": if torrent { "torrent" } else { "usenet" },
        "indexerFlags": if torrent { release.indexer_flags.0 & 127 } else { 0 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_parser::music_quality_parser::parse_music_quality;

    #[test]
    fn quality_weight_is_the_place_in_lidarrs_default_profile() {
        let unknown = parse_music_quality("Artist - Album", None, 0, 0);
        assert_eq!(quality_weight(&unknown), unknown.revision.version);
        let flac = parse_music_quality("Artist - Album [FLAC]", None, 0, 0);
        let mp3 = parse_music_quality("Artist - Album [MP3-320]", None, 0, 0);
        assert!(
            quality_weight(&flac) > quality_weight(&mp3),
            "FLAC weighs more than MP3-320: {} against {}",
            quality_weight(&flac),
            quality_weight(&mp3)
        );
        // Version 1, the first revision.
        assert_eq!(quality_weight(&flac) % 100, flac.revision.version);
    }
}
