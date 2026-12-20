//! Radarr's `/api/v3/release` (`ReleaseController`; D134): a movie's
//! interactive search, its results kept 30 minutes for grabbing.

use axum::Json;
use axum::extract::{RawQuery, State};
use chrono::Utc;
use denkeeper_api::MovieReleaseResource;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_quality_parser::{MovieQualityModel, parse_movie_quality};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::movie_search::movie_decision::MovieDecision;
use crate::movie_search::movie_release_search::{MovieSearchError, interactive_movie_search};
use crate::movie_search::movie_specs::flag_names;

/// Searches for `movieId`. Radarr lists the RSS feeds without one; that
/// comes with the movies' RSS sync (17g4), until then a 400.
pub async fn search(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieReleaseResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let Some(movie_id) = query.int("movieId")? else {
        return Err(ApiError::BadRequest(
            "Listing the RSS feeds isn't supported yet: search with movieId".to_owned(),
        ));
    };
    let decisions = match interactive_movie_search(&api.pool, movie_id).await {
        Ok(decisions) => decisions,
        Err(MovieSearchError::Failed(message)) => return Err(ApiError::BadRequest(message)),
        Err(MovieSearchError::Database(error)) => return Err(error.into()),
    };
    api.releases.store_movies(&decisions).await;
    let resources = decisions
        .iter()
        .enumerate()
        .map(|(weight, decision)| {
            resource(
                decision,
                Some(movie_id),
                i32::try_from(weight).unwrap_or(i32::MAX),
            )
        })
        .collect();
    Ok(Json(resources))
}

fn quality_json(quality: &MovieQualityModel) -> Value {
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
