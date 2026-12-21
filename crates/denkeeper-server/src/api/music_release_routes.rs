//! Lidarr's `GET /api/v1/release` (`ReleaseController`; D177): an album's
//! or an artist's interactive search, or the RSS feeds' decisions, best
//! first, each kept 30 minutes for a grab. Ported from Lidarr's
//! `ReleaseController`, `ReleaseControllerBase` and `ReleaseResource`
//! (GPLv3, Copyright Team Lidarr).

use axum::Json;
use axum::extract::{RawQuery, State};
use chrono::Utc;
use denkeeper_indexers::DownloadProtocol;
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use denkeeper_profiles::music_profiles::music_default_profile;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::music_search::music_decision::MusicDecision;
use crate::music_search::music_release_search::{
    MusicSearchError, MusicTarget, interactive_music_search, music_rss_decisions,
};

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

/// Lidarr's `QualityWeight`: the quality's place in its default profile
/// (`GetDefaultProfile("")`, whatever the artist's) times 100, plus the
/// revision.
fn quality_weight(quality: &MusicQualityModel) -> i32 {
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

fn quality_json(quality: &MusicQualityModel) -> Value {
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
fn resource(decision: &MusicDecision, weight: i32) -> Value {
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
        assert!(quality_weight(&flac) > quality_weight(&mp3));
        // Version 1, the first revision.
        assert_eq!(quality_weight(&flac) % 100, flac.revision.version);
    }
}
