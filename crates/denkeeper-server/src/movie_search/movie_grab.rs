//! Grabbing a movie release (Radarr's `DownloadService.DownloadReport`;
//! D135): one of the movies' clients chosen as for the shows, the release
//! handed over, then the tracked download and a `grabbed` history row in
//! one transaction, with the grab's notice (D166). Seed goals come from
//! the movie indexer.

use chrono::{DateTime, Duration, Utc};
use denkeeper_db::downloads::{self, DownloadClientRow, MovieGrab};
use denkeeper_db::indexers;
use denkeeper_db::movies::NewMovieHistory;
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::{AddRequest, SeedGoal};
use denkeeper_indexers::DownloadProtocol;
use denkeeper_matching::find_movie::MovieMatchType;
use denkeeper_notifications::{Event, NoticeDownload, NoticeRelease};
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_profiles::Library;
use serde_json::{Map, Value, json};

use crate::client_cache;
use crate::movie_search::movie_decision::MovieDecision;
use crate::movie_search::movie_specs::flag_names;
use crate::notifications::notice_builder;
use crate::search::grab::{
    GrabError, ReleaseSource, choose_clients, plan_grab, release_source, send_release,
};

/// What to grab, for which movie.
#[derive(Debug, Clone)]
pub struct MovieGrabRequest {
    pub decision: MovieDecision,
    pub movie_id: i32,
    /// The extra version grabbed for (D186); `None` for the main one.
    pub version_id: Option<i32>,
    /// The client the user picked, else chosen as Radarr.
    pub download_client_id: Option<i32>,
    /// The movie's tags, for choosing a client.
    pub movie_tags: Vec<i32>,
    /// Radarr's `IsRecentMovie`: the client's recent priority.
    pub recent: bool,
    pub source: ReleaseSource,
}

/// Radarr's `IsRecentMovie`: released physically or digitally in the last
/// 21 days, or in cinemas in the last 120.
#[must_use]
pub fn is_recent_movie(
    in_cinemas: Option<DateTime<Utc>>,
    physical_release: Option<DateTime<Utc>>,
    digital_release: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    let since = |days| now - Duration::days(days);
    physical_release.is_some_and(|date| date >= since(21))
        || digital_release.is_some_and(|date| date >= since(21))
        || in_cinemas.is_some_and(|date| date >= since(120))
}

/// Sends the release to one of the movies' clients and records the grab.
/// Returns the download id (empty for a blackhole).
///
/// # Errors
/// [`GrabError`]: the release couldn't be fetched, no client took it, or
/// the database's.
pub async fn grab_movie(pool: &PgPool, request: &MovieGrabRequest) -> Result<String, GrabError> {
    let release = &request.decision.release;
    let protocol = release.protocol.as_str();
    let clients = choose_clients(
        pool,
        Library::Movies,
        request.download_client_id,
        protocol,
        request.decision.source.id,
        &request.movie_tags,
    )
    .await?;
    if clients.is_empty() {
        return Err(GrabError::Client(format!(
            "No {protocol} download client available"
        )));
    }
    if crate::dry_run::active() {
        return Err(plan_grab(
            pool,
            Library::Movies,
            release,
            &request.decision.source.name,
            &clients,
        )
        .await);
    }
    let (source, hash, file_name) = release_source(release, &clients, Library::Movies).await?;
    let add = AddRequest {
        hash,
        source,
        recent: request.recent,
        seed: seed_goal(pool, &request.decision).await?,
        file_name,
        // Radarr's clients don't tag downloads.
        series_tag_labels: Vec::new(),
    };
    let (client, download_id) = send_release(&clients, Library::Movies, release, &add).await?;
    record(pool, request, &client, &download_id).await?;
    Ok(download_id)
}

/// Radarr's `SeedConfigProvider`: the movie indexer's seed ratio and time.
async fn seed_goal(pool: &PgPool, decision: &MovieDecision) -> Result<SeedGoal, GrabError> {
    if decision.release.protocol != DownloadProtocol::Torrent {
        return Ok(SeedGoal::default());
    }
    let Some(row) = indexers::indexer(pool, Library::Movies, decision.source.id).await? else {
        return Ok(SeedGoal::default());
    };
    let Ok(indexer) = client_cache::movie_indexer(
        row.id,
        &row.definition.implementation,
        &row.definition.settings,
    ) else {
        return Ok(SeedGoal::default());
    };
    Ok(SeedGoal {
        ratio: indexer.settings().seed_ratio,
        idle_minutes: indexer.settings().seed_time,
    })
}

/// The tracked download and the history row, together. A blackhole gives
/// no download id: only the history row (as the shows', D82).
async fn record(
    pool: &PgPool,
    request: &MovieGrabRequest,
    client: &DownloadClientRow,
    download_id: &str,
) -> Result<(), GrabError> {
    let decision = &request.decision;
    let release = &decision.release;
    let mut transaction = pool.begin().await?;
    let tracked = !download_id.is_empty();
    if tracked {
        let tracked_id = downloads::record_movie_grab(
            &mut transaction,
            &MovieGrab {
                download_client_id: client.id,
                download_id: download_id.to_owned(),
                protocol: release.protocol.as_str().to_owned(),
                title: release.title.clone(),
                indexer: decision.source.name.clone(),
                movie_id: request.movie_id,
            },
        )
        .await?;
        denkeeper_db::movies::link_download_version(
            &mut transaction,
            tracked_id,
            request.version_id,
        )
        .await?;
    }
    let quality = decision.parsed.as_ref().map(|parsed| parsed.quality);
    let history_id = NewMovieHistory {
        movie_id: request.movie_id,
        event_type: "grabbed",
        quality_id: quality.map_or(0, |quality| quality.quality.id),
        revision_version: quality.map_or(1, |quality| revision_part(quality.revision.version)),
        revision_real: quality.map_or(0, |quality| revision_part(quality.revision.real)),
        revision_is_repack: quality.is_some_and(|quality| quality.revision.is_repack),
        source_title: release.title.clone(),
        download_id: tracked.then(|| download_id.to_owned()),
        languages: decision.languages.clone(),
        data: Value::Object(history_data(request, client)),
    }
    .insert(&mut transaction)
    .await?;
    if let Some(version_id) = request.version_id {
        denkeeper_db::movies::link_history_version(&mut *transaction, history_id, version_id)
            .await?;
    }
    // Radarr's `MovieGrabbedEvent` message.
    let mut notice =
        notice_builder::movie_notice(&mut transaction, Event::Grab, request.movie_id).await?;
    let flags = flag_names(release.indexer_flags.radarr_bits());
    notice.release = Some(NoticeRelease {
        title: release.title.clone(),
        indexer: Some(decision.source.name.clone()),
        size: release.size,
        quality: quality
            .map(|quality| quality.quality.name.to_owned())
            .unwrap_or_default(),
        quality_version: quality.map_or(1, |quality| quality.revision.version),
        release_group: decision
            .parsed
            .as_ref()
            .and_then(|parsed| parsed.release_group.clone()),
        custom_formats: decision
            .custom_formats
            .iter()
            .map(|(_, name)| name.clone())
            .collect(),
        custom_format_score: decision.custom_format_score,
        languages: decision
            .languages
            .iter()
            .filter_map(|id| MovieLanguage::by_id(*id))
            .map(|language| json!({"id": language.id, "name": language.name}))
            .collect(),
        indexer_flags: if flags == "0" {
            Vec::new()
        } else {
            flags.split(", ").map(str::to_owned).collect()
        },
    });
    notice.download = Some(NoticeDownload {
        client: Some(client.definition.name.clone()),
        client_type: Some(client.definition.implementation.clone()),
        download_id: tracked.then(|| download_id.to_owned()),
    });
    notice_builder::queue(&mut transaction, &notice).await?;
    transaction.commit().await?;
    Ok(())
}

fn revision_part(value: i32) -> i16 {
    i16::try_from(value).unwrap_or(i16::MAX)
}

/// Radarr's grabbed history data (`HistoryService.Handle(MovieGrabbedEvent)`),
/// camelCase as its API shows it; absent values are left out.
fn history_data(request: &MovieGrabRequest, client: &DownloadClientRow) -> Map<String, Value> {
    let decision = &request.decision;
    let release = &decision.release;
    let parsed = decision.parsed.as_ref();
    let age = Utc::now() - release.publish_date;
    let mut data = Map::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            data.insert(key.to_owned(), Value::String(value));
        }
    };
    put("indexer", Some(decision.source.name.clone()));
    put("nzbInfoUrl", release.info_url.clone());
    put(
        "releaseGroup",
        parsed.and_then(|parsed| parsed.release_group.clone()),
    );
    put("age", Some(age.num_days().to_string()));
    #[expect(clippy::cast_precision_loss, reason = "seconds of a release's age")]
    let seconds = age.num_seconds() as f64;
    put("ageHours", Some(format!("{}", seconds / 3600.0)));
    put("ageMinutes", Some(format!("{}", seconds / 60.0)));
    put(
        "publishedDate",
        Some(
            release
                .publish_date
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string(),
        ),
    );
    put(
        "downloadClient",
        Some(client.definition.implementation.clone()),
    );
    put("downloadClientName", Some(client.definition.name.clone()));
    put("size", Some(release.size.to_string()));
    put("downloadUrl", release.download_url.clone());
    put("guid", Some(release.guid.clone()));
    put("tmdbId", Some(release.tmdb_id.to_string()));
    put(
        "imdbId",
        Some(
            release
                .imdb_id
                .as_deref()
                .and_then(|id| id.trim_start_matches("tt").parse::<i32>().ok())
                .unwrap_or(0)
                .to_string(),
        ),
    );
    put(
        "protocol",
        Some(
            match release.protocol {
                DownloadProtocol::Usenet => "1",
                DownloadProtocol::Torrent => "2",
            }
            .to_owned(),
        ),
    );
    put(
        "customFormatScore",
        Some(decision.custom_format_score.to_string()),
    );
    put(
        "movieMatchType",
        Some(
            match decision.match_type {
                Some(MovieMatchType::Title) => "Title",
                Some(MovieMatchType::Id) => "Id",
                None => "Unknown",
            }
            .to_owned(),
        ),
    );
    put("releaseSource", Some(request.source.as_str().to_owned()));
    put(
        "indexerFlags",
        Some(flag_names(release.indexer_flags.radarr_bits())),
    );
    put("indexerId", Some(decision.source.id.to_string()));
    put(
        "releaseHash",
        parsed
            .map(|parsed| parsed.release_hash.clone())
            .filter(|hash| !hash.trim().is_empty()),
    );
    if release.protocol == DownloadProtocol::Torrent {
        put("torrentInfoHash", release.info_hash.clone());
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn recent_movies_are_radarrs() {
        let now = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
        let days = |n| Some(now - Duration::days(n));
        assert!(is_recent_movie(None, days(20), None, now));
        assert!(!is_recent_movie(None, days(22), days(22), now));
        assert!(is_recent_movie(days(100), None, None, now));
        assert!(!is_recent_movie(days(121), None, None, now));
        assert!(!is_recent_movie(None, None, None, now));
    }
}
