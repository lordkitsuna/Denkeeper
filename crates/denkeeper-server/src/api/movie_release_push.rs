//! Radarr's `POST /api/v3/release/push` (`ReleasePushController`; D137): a
//! release found elsewhere, judged as RSS sync judges one, then grabbed or
//! held the same way.

use std::collections::HashMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use chrono::Utc;
use denkeeper_api::{MovieReleaseResource, ValidationFailure};
use denkeeper_db::sqlx::PgPool;
use denkeeper_db::{downloads, indexers};
use denkeeper_indexers::{DownloadProtocol, IndexerFlags, ReleaseInfo};
use denkeeper_profiles::Library;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_release_routes::resource;
use crate::api::release_push::{PushFields, validate_push};
use crate::api::series_edit::read_body;
use crate::movie_search::movie_decision::{MovieContext, MovieDecision, MovieSource};
use crate::movie_search::movie_process::process_movie_decisions;
use crate::movie_search::movie_release_search::{
    decide_movie_releases, movie_decision_settings, movie_source,
};
use crate::search::grab::ReleaseSource;
use crate::search::indexer_health;
use crate::search::release_specs::Mode;

/// Radarr's `PushLock`: one pushed release judged and grabbed at a time.
static PUSH: Mutex<()> = Mutex::const_new(());

/// What a push reads of the posted `ReleaseResource`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MoviePush {
    title: Option<String>,
    download_url: Option<String>,
    magnet_url: Option<String>,
    info_url: Option<String>,
    comment_url: Option<String>,
    size: Option<i64>,
    indexer_id: Option<i32>,
    indexer: Option<String>,
    /// A name or Radarr's number.
    protocol: Option<Value>,
    publish_date: Option<Value>,
    tmdb_id: Option<i32>,
    /// Digits, without `tt`.
    imdb_id: Option<i32>,
    info_hash: Option<String>,
    seeders: Option<i32>,
    leechers: Option<i32>,
    /// Radarr's bits; read for torrents only, as Radarr.
    indexer_flags: Option<Value>,
    download_client_id: Option<i32>,
    download_client: Option<String>,
}

/// Radarr's `ReleaseResource.ToModel`, with the push guid.
fn release(
    push: &MoviePush,
    protocol: DownloadProtocol,
    date: chrono::DateTime<Utc>,
) -> ReleaseInfo {
    let torrent = protocol == DownloadProtocol::Torrent;
    let filled = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    ReleaseInfo {
        guid: format!("PUSH-{}", push.download_url.as_deref().unwrap_or_default()),
        title: push.title.clone().unwrap_or_default(),
        size: push.size.unwrap_or(0),
        download_url: filled(&push.download_url),
        info_url: filled(&push.info_url),
        comment_url: filled(&push.comment_url),
        publish_date: date,
        languages: Vec::new(),
        tvdb_id: 0,
        tvrage_id: 0,
        tmdb_id: push.tmdb_id.unwrap_or(0),
        movie_languages: Vec::new(),
        imdb_id: push
            .imdb_id
            .filter(|id| *id > 0)
            .map(|id| format!("tt{id:07}")),
        indexer_flags: IndexerFlags::from_radarr_bits(
            push.indexer_flags
                .as_ref()
                .and_then(Value::as_i64)
                .and_then(|bits| i32::try_from(bits).ok())
                .filter(|_| torrent)
                .unwrap_or(0),
        ),
        protocol,
        info_hash: filled(&push.info_hash).filter(|_| torrent),
        magnet_url: filled(&push.magnet_url).filter(|_| torrent),
        seeders: push.seeders.filter(|_| torrent),
        peers: match (push.seeders, push.leechers) {
            (Some(seeders), Some(leechers)) if torrent => Some(seeders.saturating_add(leechers)),
            _ => None,
        },
    }
}

/// Radarr's `ResolveIndexer`: an id without a name takes the indexer's
/// name (an unknown id is no indexer); a name without an id, the
/// indexer's id. A movie indexer that doesn't exist is no indexer here.
async fn source(pool: &PgPool, push: &MoviePush) -> Result<MovieSource, ApiError> {
    let all = indexers::indexers(pool, Library::Movies).await?;
    let id = push.indexer_id.unwrap_or(0);
    let name = push
        .indexer
        .as_deref()
        .filter(|name| !name.trim().is_empty());
    let found = if id == 0 {
        name.and_then(|name| {
            all.iter()
                .find(|row| row.definition.name.eq_ignore_ascii_case(name))
        })
    } else {
        all.iter().find(|row| row.id == id)
    };
    if found.is_none() && (id != 0 || name.is_some()) {
        tracing::debug!(indexer = name, id, "a pushed release's indexer isn't known");
    }
    let mut source = found.map_or_else(
        || MovieSource {
            name: name.unwrap_or_default().to_owned(),
            ..MovieSource::default()
        },
        |row| {
            let mut source = movie_source(row);
            // Radarr keeps the pushed name when both are given.
            if id != 0
                && let Some(name) = name
            {
                name.clone_into(&mut source.name);
            }
            source
        },
    );
    // Radarr's `BlockedIndexerSpecification` reads the indexer's back-off
    // for a pushed release too.
    source.blocked_till = indexer_health::blocked_till(pool, source.id).await;
    Ok(source)
}

/// Radarr's `ResolveDownloadClientId`: the id given, else the movies'
/// client of that name.
async fn download_client(pool: &PgPool, push: &MoviePush) -> Result<Option<i32>, ApiError> {
    if push.download_client_id.unwrap_or(0) != 0 {
        return Ok(push.download_client_id);
    }
    let Some(name) = push
        .download_client
        .as_deref()
        .filter(|name| !name.trim().is_empty())
    else {
        return Ok(push.download_client_id);
    };
    let found = downloads::download_clients(pool, Library::Movies)
        .await?
        .into_iter()
        .find(|row| row.definition.name.eq_ignore_ascii_case(name))
        .map(|row| row.id);
    if found.is_none() {
        tracing::debug!(name, "a pushed release's download client isn't known");
    }
    Ok(found.or(push.download_client_id))
}

/// Judges the release as RSS sync would, then grabs or holds it.
async fn judge_and_process(
    pool: &PgPool,
    source: MovieSource,
    release: ReleaseInfo,
    download_client_id: Option<i32>,
) -> Result<Option<MovieDecision>, ApiError> {
    let context = MovieContext {
        mode: Mode::Rss,
        searched_movie: None,
        pushed: true,
        settings: movie_decision_settings(pool).await?,
        now: Utc::now(),
    };
    let (decisions, judges) =
        decide_movie_releases(pool, vec![(source, release)], &context, HashMap::new()).await?;
    let decision = decisions.into_iter().next();
    if let Some(decision) = &decision {
        process_movie_decisions(
            pool,
            vec![decision.clone()],
            &judges,
            ReleaseSource::ReleasePush,
            download_client_id,
        )
        .await?;
    }
    Ok(decision)
}

/// 200 with the decision as a one-item list; 400 when invalid or the title
/// can't be parsed.
pub async fn push(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<MovieReleaseResource>>, ApiError> {
    let posted: Value = read_body(&headers, &body, "release")?;
    let push: MoviePush = denkeeper_api::case_insensitive::from_value(posted)
        .map_err(|error| ApiError::BadRequest(error.to_string()))?;
    tracing::info!(
        title = push.title.as_deref().unwrap_or_default(),
        url = push
            .download_url
            .as_deref()
            .or(push.magnet_url.as_deref())
            .unwrap_or_default(),
        "release pushed"
    );
    let (protocol, date) = validate_push(&PushFields {
        title: push.title.as_deref(),
        download_url: push.download_url.as_deref(),
        magnet_url: push.magnet_url.as_deref(),
        protocol: push.protocol.as_ref(),
        publish_date: push.publish_date.as_ref(),
    })?;
    let release = release(&push, protocol, date);
    let source = source(&api.pool, &push).await?;
    let download_client_id = download_client(&api.pool, &push).await?;
    let decision = {
        let _turn = PUSH.lock().await;
        judge_and_process(&api.pool, source, release, download_client_id).await?
    };
    let Some(decision) = decision.filter(|decision| decision.parsed.is_some()) else {
        return Err(ApiError::Validation(vec![ValidationFailure::rule(
            "Title",
            "",
            "Unable to parse".to_owned(),
            json!(push.title),
        )]));
    };
    Ok(Json(vec![resource(&decision, None, 0)]))
}
