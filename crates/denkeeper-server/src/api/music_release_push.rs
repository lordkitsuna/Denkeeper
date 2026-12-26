//! Lidarr's `POST /api/v1/release/push` (`ReleasePushController`; D177): a
//! release found elsewhere, judged as RSS sync judges one, then grabbed or
//! held the same way.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use chrono::Utc;
use denkeeper_api::ValidationFailure;
use denkeeper_db::sqlx::PgPool;
use denkeeper_db::{downloads, indexers};
use denkeeper_indexers::{DownloadProtocol, IndexerFlags, ReleaseInfo};
use denkeeper_profiles::Library;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::music_release_routes::resource;
use crate::api::release_push::{PushFields, validate_push};
use crate::api::series_edit::read_body;
use crate::music_search::music_decision::{MusicContext, MusicDecision, MusicSource};
use crate::music_search::music_process::process_music_decisions;
use crate::music_search::music_release_search::{
    decide_music_releases, music_decision_settings, music_source,
};
use crate::search::grab::ReleaseSource;
use crate::search::indexer_health;
use crate::search::release_specs::Mode;

/// Lidarr's `PushLock`: one pushed release judged and grabbed at a time.
static PUSH: Mutex<()> = Mutex::const_new(());

/// What a push reads of the posted `ReleaseResource`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MusicPush {
    title: Option<String>,
    download_url: Option<String>,
    magnet_url: Option<String>,
    info_url: Option<String>,
    comment_url: Option<String>,
    size: Option<i64>,
    indexer_id: Option<i32>,
    indexer: Option<String>,
    /// `usenet`/`torrent` or Lidarr's class names.
    protocol: Option<String>,
    publish_date: Option<Value>,
    info_hash: Option<String>,
    seeders: Option<i32>,
    leechers: Option<i32>,
    /// Lidarr's bits (Sonarr's first seven); read for torrents only.
    indexer_flags: Option<i32>,
    download_client_id: Option<i32>,
    download_client: Option<String>,
}

/// Lidarr's `ResolveDownloadProtocol`: its class names
/// (`TorrentDownloadProtocol`) and their short forms, any case.
fn protocol_name(name: Option<&str>) -> Option<Value> {
    let name = name?.trim();
    let short = name
        .len()
        .checked_sub("DownloadProtocol".len())
        .filter(|end| name.is_char_boundary(*end))
        .filter(|end| name[*end..].eq_ignore_ascii_case("DownloadProtocol"))
        .map_or(name, |end| &name[..end]);
    Some(json!(short))
}

/// Lidarr's `ReleaseResource.ToModel`, with the push guid. Lidarr maps
/// before resolving the protocol, so a push saying `torrent` (not
/// `TorrentDownloadProtocol`) loses its torrent fields there; here a
/// torrent keeps them whichever name it was given.
fn release(
    push: &MusicPush,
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
        tmdb_id: 0,
        movie_languages: Vec::new(),
        imdb_id: None,
        indexer_flags: IndexerFlags(push.indexer_flags.filter(|_| torrent).unwrap_or(0) & 127),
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

/// Lidarr's `ResolveIndexer`: a name without an id takes the music
/// indexer of that name; an id without a name, the indexer's name (an
/// unknown id is no indexer). Both given are kept as given, as Lidarr.
async fn source(pool: &PgPool, push: &MusicPush) -> Result<MusicSource, ApiError> {
    let all = indexers::indexers(pool, Library::Music).await?;
    let id = push.indexer_id.unwrap_or(0);
    let name = push
        .indexer
        .as_deref()
        .filter(|name| !name.trim().is_empty());
    let found = match (id, name) {
        (0, Some(name)) => all
            .iter()
            .find(|row| row.definition.name.eq_ignore_ascii_case(name)),
        (0, None) => None,
        _ => all.iter().find(|row| row.id == id),
    };
    if found.is_none() && (id != 0 || name.is_some()) {
        tracing::debug!(indexer = name, id, "a pushed release's indexer isn't known");
    }
    let mut source = found.map_or_else(
        || MusicSource {
            name: name.unwrap_or_default().to_owned(),
            ..MusicSource::default()
        },
        |row| {
            let mut source = music_source(row);
            if id != 0
                && let Some(name) = name
            {
                name.clone_into(&mut source.name);
            }
            source
        },
    );
    // Lidarr's `BlockedIndexerSpecification` reads the indexer's back-off
    // for a pushed release too.
    source.blocked_till = indexer_health::blocked_till(pool, source.id).await;
    Ok(source)
}

/// Lidarr's `ResolveDownloadClientId`: the id given, else the music
/// client of that name.
async fn download_client(pool: &PgPool, push: &MusicPush) -> Result<Option<i32>, ApiError> {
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
    let found = downloads::download_clients(pool, Library::Music)
        .await?
        .into_iter()
        .find(|row| row.definition.name.eq_ignore_ascii_case(name))
        .map(|row| row.id);
    if found.is_none() {
        tracing::debug!(name, "a pushed release's download client isn't known");
    }
    Ok(found.or(push.download_client_id))
}

/// Judges the release as RSS sync would (Lidarr's `GetRssDecision` with
/// `pushedRelease`), then grabs or holds it.
async fn judge_and_process(
    pool: &PgPool,
    source: MusicSource,
    release: ReleaseInfo,
    download_client_id: Option<i32>,
) -> Result<Option<MusicDecision>, ApiError> {
    let context = MusicContext {
        mode: Mode::Rss,
        searched: None,
        settings: music_decision_settings(pool).await?,
        now: Utc::now(),
    };
    let decision = decide_music_releases(pool, vec![(source, release)], &context, None)
        .await?
        .into_iter()
        .next();
    if let Some(decision) = &decision {
        process_music_decisions(
            pool,
            vec![decision.clone()],
            ReleaseSource::ReleasePush,
            download_client_id,
        )
        .await?;
    }
    Ok(decision)
}

/// 200 with the decision (one resource, as Lidarr's); 400 when invalid or
/// the title can't be parsed.
pub async fn push(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let posted: Value = read_body(&headers, &body, "release")?;
    let push: MusicPush = denkeeper_api::case_insensitive::from_value(posted)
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
    let protocol = protocol_name(push.protocol.as_deref());
    let (protocol, date) = validate_push(&PushFields {
        title: push.title.as_deref(),
        download_url: push.download_url.as_deref(),
        magnet_url: push.magnet_url.as_deref(),
        protocol: protocol.as_ref(),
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
    Ok(Json(resource(&decision, 0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lidarrs_protocol_names_are_read() {
        for (given, read) in [
            ("TorrentDownloadProtocol", "Torrent"),
            ("usenetdownloadprotocol", "usenet"),
            ("torrent", "torrent"),
            ("DownloadProtocol", ""),
        ] {
            assert_eq!(protocol_name(Some(given)), Some(json!(read)), "{given}");
        }
        assert_eq!(protocol_name(None), None);
    }
}
