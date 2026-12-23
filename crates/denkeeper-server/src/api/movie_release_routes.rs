//! Radarr's `/api/v3/release` (`ReleaseController`; D134, D135): a movie's
//! interactive search, its results kept 30 minutes, and grabbing one.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use chrono::Utc;
use denkeeper_api::{MovieReleaseResource, ValidationFailure};
use denkeeper_db::movies::{self, MovieHistoryRow};
use denkeeper_indexers::{DownloadProtocol, ReleaseInfo};
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_quality_parser::{MovieQualityModel, parse_movie_quality};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::movie_search::movie_decision::MovieDecision;
use crate::movie_search::movie_grab::{MovieGrabRequest, grab_movie, is_recent_movie};
use crate::movie_search::movie_release_search::{
    MovieSearchError, history_size, interactive_movie_search,
};
use crate::movie_search::movie_specs::flag_names;
use crate::search::grab::{GrabError, ReleaseSource};
use crate::search::release_comparer::{Recorded, same_nzb, same_torrent};

/// Searches for `movieId`; without one, Radarr's `GetRss`: the movie
/// indexers' feeds judged as RSS, best first, nothing grabbed (D140).
pub async fn search(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieReleaseResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let Some(movie_id) = query.int("movieId")? else {
        let mut decisions =
            crate::movie_search::movie_rss_sync::movie_rss_releases(&api.pool).await?;
        crate::movie_search::movie_decision::prioritize_movies(&mut decisions, chrono::Utc::now());
        api.releases.store_movies(&decisions).await;
        let resources = decisions
            .iter()
            .enumerate()
            .map(|(weight, decision)| {
                resource(decision, None, i32::try_from(weight).unwrap_or(i32::MAX))
            })
            .collect();
        return Ok(Json(resources));
    };
    let decisions = match interactive_movie_search(&api.pool, movie_id).await {
        Ok(decisions) => decisions,
        Err(MovieSearchError::Failed(message)) => return Err(ApiError::BadRequest(message)),
        Err(MovieSearchError::Database(error)) => return Err(error.into()),
    };
    api.releases.store_movies(&decisions).await;
    let history = movies::movie_history_of(&api.pool, movie_id, None).await?;
    let resources = decisions
        .iter()
        .enumerate()
        .map(|(weight, decision)| {
            let mut resource = resource(
                decision,
                Some(movie_id),
                i32::try_from(weight).unwrap_or(i32::MAX),
            );
            resource.history = release_history(&decision.release, &decision.source.name, &history);
            resource
        })
        .collect();
    Ok(Json(resources))
}

/// Radarr's `AddHistory`: the movie's grab of this release (by guid or info
/// URL; else a torrent by hash, then by title and indexer; an NZB as the
/// blocklist compares them, D136) and that download's failure, if any.
fn release_history(
    release: &ReleaseInfo,
    indexer: &str,
    history: &[MovieHistoryRow],
) -> Option<Value> {
    let grabs = || history.iter().filter(|row| row.event_type == "grabbed");
    let text = |row: &'_ MovieHistoryRow, key: &str| -> Option<String> {
        row.data[key].as_str().map(str::to_owned)
    };
    let recorded = |row: &MovieHistoryRow| (text(row, "indexer"), history_size(row));
    let same = |row: &MovieHistoryRow, check: fn(&Recorded<'_>, &ReleaseInfo, &str) -> bool| {
        let (row_indexer, size) = recorded(row);
        check(
            &Recorded {
                title: &row.source_title,
                protocol: "",
                indexer: row_indexer.as_deref(),
                // Radarr compares the grab's date here.
                published_date: Some(row.date),
                size,
                torrent_info_hash: None,
            },
            release,
            indexer,
        )
    };
    let mut grabbed = grabs().find(|row| {
        text(row, "guid").is_some_and(|guid| guid == release.guid)
            || text(row, "nzbInfoUrl").is_some_and(|url| {
                !url.trim().is_empty() && release.info_url.as_deref() == Some(url.as_str())
            })
    });
    if grabbed.is_none() {
        grabbed = match release.protocol {
            DownloadProtocol::Torrent => {
                let hashed = release
                    .info_hash
                    .as_deref()
                    .is_some_and(|hash| !hash.trim().is_empty());
                hashed
                    .then(|| grabs().find(|row| same(row, same_torrent)))
                    .flatten()
                    .or_else(|| {
                        grabs().find(|row| {
                            row.source_title == release.title
                                && text(row, "protocol").as_deref() == Some("2")
                                && same(row, same_torrent)
                        })
                    })
            }
            DownloadProtocol::Usenet => grabs().find(|row| same(row, same_nzb)),
        };
    }
    let grabbed = grabbed?;
    let failed = history
        .iter()
        .find(|row| row.event_type == "downloadFailed" && row.download_id == grabbed.download_id);
    let mut resource = json!({"grabbed": grabbed.date});
    if let Some(failed) = failed {
        resource["failed"] = json!(failed.date);
    }
    Some(resource)
}

/// What a grab reads of the posted `ReleaseResource`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GrabBody {
    guid: Option<String>,
    indexer_id: i32,
    movie_id: Option<i32>,
    download_client_id: Option<i32>,
    should_override: Option<bool>,
    /// `QualityModel`.
    quality: Option<Value>,
    /// `{id, name}` objects.
    languages: Option<Vec<Value>>,
}

/// Radarr's `DownloadRelease`: grabs a release a search found in the last
/// 30 minutes. With `shouldOverride` the movie, quality and languages are
/// the user's; a release of no movie needs `movieId`. 200 echoes the
/// request.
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
        .find_movie(request.indexer_id, guid.unwrap_or_default())
        .await
    else {
        tracing::debug!("release not in the cache; the 30 minutes probably passed");
        return Err(ApiError::Missing(
            "Couldn't find requested release in cache, try searching again".to_owned(),
        ));
    };
    if request.should_override == Some(true) {
        let (Some(movie_id), Some(quality), Some(languages)) =
            (request.movie_id, &request.quality, &request.languages)
        else {
            return Err(ApiError::BadRequest(
                "movieId, quality and languages are needed to override".to_owned(),
            ));
        };
        decision.movie_id = Some(movie_id);
        if let Some(parsed) = decision.parsed.as_mut() {
            overridden_quality(&mut parsed.quality, quality);
        }
        decision.languages = languages
            .iter()
            .filter_map(|language| language["id"].as_i64())
            .filter_map(|id| i32::try_from(id).ok())
            .collect();
    }
    let Some(movie_id) = decision.movie_id.or(request.movie_id) else {
        return Err(ApiError::Missing(
            "Unable to find matching movie, will need to be manually provided".to_owned(),
        ));
    };
    let Some(movie) = movies::movie(&api.pool, movie_id).await? else {
        return Err(ApiError::Missing(format!(
            "Movie with ID {movie_id} does not exist"
        )));
    };
    decision.movie_id = Some(movie_id);
    let grab_request = MovieGrabRequest {
        decision,
        version_id: None,
        movie_id,
        download_client_id: request.download_client_id,
        movie_tags: movie.tags,
        recent: is_recent_movie(
            movie.in_cinemas,
            movie.physical_release,
            movie.digital_release,
            Utc::now(),
        ),
        source: ReleaseSource::InteractiveSearch,
    };
    match grab_movie(&api.pool, &grab_request).await {
        Ok(_) => Ok(Json(posted)),
        Err(GrabError::Release(message)) => {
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

/// The user's quality in place of the parsed one: a known quality id and
/// the revision's numbers, where given.
pub(crate) fn overridden_quality(quality: &mut MovieQualityModel, given: &Value) {
    if let Some(found) = given["quality"]["id"]
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(denkeeper_parser::movie_quality::MovieQuality::find_by_id)
    {
        quality.quality = found;
    }
    let revision = &given["revision"];
    let number = |key: &str| revision[key].as_i64().and_then(|n| i32::try_from(n).ok());
    if let Some(version) = number("version") {
        quality.revision.version = version;
    }
    if let Some(real) = number("real") {
        quality.revision.real = real;
    }
    if let Some(repack) = revision["isRepack"].as_bool() {
        quality.revision.is_repack = repack;
    }
}

pub(crate) fn quality_json(quality: &MovieQualityModel) -> Value {
    json!({
        "quality": serde_json::to_value(quality.quality).unwrap_or(Value::Null),
        "revision": {
            "version": quality.revision.version,
            "real": quality.revision.real,
            "isRepack": quality.revision.is_repack,
        },
    })
}

/// Radarr's `ToResource` and `MapDecision`: `releaseWeight` is the place in
/// the prioritized list; an unparsed release shows the quality its title
/// reads as.
pub(crate) fn resource(
    decision: &MovieDecision,
    searched_movie: Option<i32>,
    weight: i32,
) -> MovieReleaseResource {
    let release = &decision.release;
    let age = Utc::now() - release.publish_date;
    let parsed = decision.parsed.as_ref();
    let quality = parsed.map_or_else(
        || parse_movie_quality(&release.title),
        |parsed| parsed.quality,
    );
    let torrent = release.protocol == denkeeper_indexers::DownloadProtocol::Torrent;
    let flags = if torrent {
        release.indexer_flags.radarr_bits()
    } else {
        0
    };
    MovieReleaseResource {
        id: 0,
        guid: release.guid.clone(),
        quality: quality_json(&quality),
        custom_formats: decision
            .custom_formats
            .iter()
            .map(|(id, name)| json!({ "id": id, "name": name }))
            .collect(),
        custom_format_score: decision.custom_format_score,
        history: None,
        quality_weight: decision.quality_weight,
        age: i32::try_from(age.num_days()).unwrap_or(i32::MAX),
        #[expect(clippy::cast_precision_loss, reason = "seconds of a release's age")]
        age_hours: age.num_seconds() as f64 / 3600.0,
        #[expect(clippy::cast_precision_loss, reason = "seconds of a release's age")]
        age_minutes: age.num_seconds() as f64 / 60.0,
        size: release.size,
        indexer_id: decision.source.id,
        indexer: decision.source.name.clone(),
        release_group: parsed.and_then(|parsed| parsed.release_group.clone()),
        sub_group: None,
        release_hash: parsed
            .map(|parsed| parsed.release_hash.clone())
            .filter(|hash| !hash.is_empty()),
        title: release.title.clone(),
        scene_source: false,
        movie_titles: parsed
            .map(|parsed| parsed.movie_titles.clone())
            .unwrap_or_default(),
        languages: decision
            .languages
            .iter()
            .map(|id| {
                let language = MovieLanguage::by_id(*id).unwrap_or(MovieLanguage::UNKNOWN);
                json!({ "id": language.id, "name": language.name })
            })
            .collect(),
        mapped_movie_id: decision.movie_id,
        approved: decision.approved(),
        temporarily_rejected: decision.temporarily_rejected(),
        rejected: !decision.approved(),
        tmdb_id: release.tmdb_id,
        imdb_id: release
            .imdb_id
            .as_deref()
            .and_then(|id| id.trim_start_matches("tt").parse().ok())
            .unwrap_or(0),
        rejections: decision
            .rejections
            .iter()
            .map(|rejection| rejection.message.clone())
            .collect(),
        publish_date: release.publish_date,
        comment_url: release.comment_url.clone(),
        download_url: release.download_url.clone(),
        info_url: release.info_url.clone(),
        movie_requested: searched_movie.is_some() && decision.movie_id == searched_movie,
        download_allowed: decision.movie_id.is_some(),
        release_weight: weight,
        edition: parsed.map(|parsed| parsed.edition.clone()),
        magnet_url: release.magnet_url.clone(),
        info_hash: release.info_hash.clone(),
        seeders: release.seeders,
        leechers: match (release.peers, release.seeders) {
            (Some(peers), Some(seeders)) => Some(peers - seeders),
            _ => None,
        },
        protocol: release.protocol.as_str().to_owned(),
        indexer_flags: if flags == 0 {
            Vec::new()
        } else {
            flag_names(flags).split(", ").map(str::to_owned).collect()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_parser::movie_quality::MovieQuality;

    #[test]
    fn qualities_read_as_radarrs_model() {
        let quality = parse_movie_quality("Movie.2020.1080p.BluRay.REAL.x264-GRP");
        let value = quality_json(&quality);
        assert_eq!(value["quality"]["id"], MovieQuality::BLURAY_1080P.id);
        assert_eq!(value["revision"]["real"], 1);
        assert_eq!(value["revision"]["isRepack"], false);
    }
}
