//! `POST /api/v5/release/push` (upstream's v5 `ReleasePushController`;
//! D76): a release found elsewhere, judged as RSS sync judges one and
//! grabbed or held the same way.

use std::collections::HashMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use chrono::{DateTime, Datelike, NaiveDateTime, Utc};
use denkeeper_api::{ReleasePushResource, ReleaseResource, ValidationFailure};
use denkeeper_db::indexers::IndexerRow;
use denkeeper_db::library::{self, EpisodeFilter};
use denkeeper_db::sqlx::PgPool;
use denkeeper_db::{downloads, indexers};
use denkeeper_indexers::{DownloadProtocol, IndexerFlags, ReleaseInfo};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::release_routes::resource;
use crate::api::series_edit::read_body;
use crate::client_cache;
use crate::search::grab::ReleaseSource;
use crate::search::indexer_health;
use crate::search::process::process_decisions;
use crate::search::release_search::{
    DecisionContext, ReleaseDecision, Source, decide, release_series,
};
use crate::search::release_specs::Mode;
use crate::search::series_judge::SeriesJudge;

/// Upstream's `PushLock`: one pushed release judged and grabbed at a time,
/// so two pushes of one episode don't both grab.
static PUSH: Mutex<()> = Mutex::const_new(());

/// `usenet` or `torrent` (names in any case, or upstream's numbers);
/// `None` for `unknown` or anything else.
fn protocol(value: Option<&Value>) -> Option<DownloadProtocol> {
    match value? {
        Value::String(name) if name.eq_ignore_ascii_case("usenet") => {
            Some(DownloadProtocol::Usenet)
        }
        Value::String(name) if name.eq_ignore_ascii_case("torrent") => {
            Some(DownloadProtocol::Torrent)
        }
        Value::Number(number) => match number.as_i64()? {
            1 => Some(DownloadProtocol::Usenet),
            2 => Some(DownloadProtocol::Torrent),
            _ => None,
        },
        _ => None,
    }
}

/// An ISO 8601 time; one without an offset is taken as UTC. `None` for
/// .NET's empty `0001-01-01` too.
fn publish_date(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let text = value?.as_str()?.trim();
    let parsed = DateTime::parse_from_rfc3339(text)
        .map(|date| date.with_timezone(&Utc))
        .or_else(|_| {
            NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").map(|date| date.and_utc())
        })
        .ok()?;
    (parsed.year() > 1).then_some(parsed)
}

fn blank(text: Option<&str>) -> bool {
    text.is_none_or(|text| text.trim().is_empty())
}

/// Upstream's `PostValidator` rules, with FluentValidation's messages.
fn validate(push: &ReleasePushResource) -> Result<(DownloadProtocol, DateTime<Utc>), ApiError> {
    validate_push(&PushFields {
        title: push.title.as_deref(),
        download_url: push.download_url.as_deref(),
        magnet_url: push.magnet_url.as_deref(),
        protocol: push.protocol.as_ref(),
        publish_date: push.publish_date.as_ref(),
    })
}

/// What both apps' push validators read.
pub(crate) struct PushFields<'a> {
    pub title: Option<&'a str>,
    pub download_url: Option<&'a str>,
    pub magnet_url: Option<&'a str>,
    pub protocol: Option<&'a Value>,
    pub publish_date: Option<&'a Value>,
}

/// Sonarr's and Radarr's push `PostValidator` rules (the same), with
/// FluentValidation's messages: the protocol and publish date read.
pub(crate) fn validate_push(
    push: &PushFields<'_>,
) -> Result<(DownloadProtocol, DateTime<Utc>), ApiError> {
    let mut failures = Vec::new();
    let not_empty = |property: &str, display: &str, attempted: Value| {
        ValidationFailure::rule(
            property,
            "NotEmptyValidator",
            format!("'{display}' must not be empty."),
            attempted,
        )
    };
    if blank(push.title) {
        failures.push(not_empty("Title", "Title", json!(push.title)));
    }
    let (no_download, no_magnet) = (blank(push.download_url), blank(push.magnet_url));
    if no_download && no_magnet {
        failures.push(not_empty(
            "DownloadUrl",
            "Download Url",
            json!(push.download_url),
        ));
        failures.push(not_empty("MagnetUrl", "Magnet Url", json!(push.magnet_url)));
    }
    let protocol = protocol(push.protocol);
    if protocol.is_none() {
        failures.push(not_empty("Protocol", "Protocol", json!(push.protocol)));
    }
    let date = publish_date(push.publish_date);
    if date.is_none() {
        failures.push(not_empty(
            "PublishDate",
            "Publish Date",
            json!(push.publish_date),
        ));
    }
    match (protocol, date) {
        (Some(protocol), Some(date)) if failures.is_empty() => Ok((protocol, date)),
        _ => Err(ApiError::Validation(failures)),
    }
}

/// Upstream's `ReleasePushResourceMapper.ToModel`, with the push guid.
fn release(
    push: &ReleasePushResource,
    protocol: DownloadProtocol,
    date: DateTime<Utc>,
) -> ReleaseInfo {
    let torrent = protocol == DownloadProtocol::Torrent;
    let filled = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    ReleaseInfo {
        guid: format!("PUSH-{}", push.download_url.as_deref().unwrap_or_default()),
        title: push.title.clone().unwrap_or_default(),
        size: push.size,
        download_url: filled(&push.download_url),
        info_url: filled(&push.info_url),
        comment_url: filled(&push.comment_url),
        publish_date: date,
        languages: Vec::new(),
        tvdb_id: push.tvdb_id,
        tvrage_id: push.tv_rage_id,
        tmdb_id: 0,
        movie_languages: Vec::new(),
        imdb_id: filled(&push.imdb_id),
        indexer_flags: IndexerFlags(push.indexer_flags),
        protocol,
        info_hash: filled(&push.info_hash)
            .filter(|_| torrent)
            .map(|hash| hash.to_lowercase()),
        magnet_url: filled(&push.magnet_url).filter(|_| torrent),
        seeders: push.seeders.filter(|_| torrent),
        peers: match (push.seeders, push.leechers) {
            (Some(seeders), Some(leechers)) if torrent => Some(seeders.saturating_add(leechers)),
            _ => None,
        },
    }
}

/// Upstream's `ResolveIndexer`: by id (which must exist) or name (logged
/// when unknown); both must agree. Unknown means no indexer.
async fn source(pool: &PgPool, push: &ReleasePushResource) -> Result<Source, ApiError> {
    let all = indexers::indexers(pool, denkeeper_profiles::Library::Series).await?;
    let name = push
        .indexer
        .as_deref()
        .filter(|name| !name.trim().is_empty());
    let by_id = (push.indexer_id > 0).then(|| all.iter().find(|row| row.id == push.indexer_id));
    let by_name = name.and_then(|name| {
        all.iter()
            .find(|row| row.definition.name.eq_ignore_ascii_case(name))
    });
    let found = match (by_id, by_name) {
        (Some(None), _) => {
            return Err(ApiError::BadRequest(format!(
                "Indexer with ID '{}' could not be found",
                push.indexer_id
            )));
        }
        (Some(Some(by_id)), Some(by_name)) if by_id.id != by_name.id => {
            return Err(ApiError::BadRequest(format!(
                "Indexer with name '{}' does not match indexer with ID '{}'",
                name.unwrap_or_default(),
                push.indexer_id
            )));
        }
        (Some(Some(row)), _) | (None, Some(row)) => Some(row),
        (None, None) => None,
    };
    if found.is_none() && name.is_some() {
        tracing::warn!(
            indexer = name,
            "indexer of a pushed release could not be found"
        );
    }
    let mut source = match found {
        Some(row) => indexer_source(row),
        None => Source::pushed(name.unwrap_or_default()),
    };
    // Upstream's `BlockedIndexerSpecification` reads the indexer's
    // back-off for a pushed release too.
    source.blocked_till = indexer_health::blocked_till(pool, source.id).await;
    Ok(source)
}

/// A known indexer's source, as RSS sync builds it: Torznab's minimum
/// seeders filled, as upstream's `TorrentSeedingSpecification` reads the
/// indexer's settings for a pushed release too. An indexer whose settings
/// don't build has none.
fn indexer_source(row: &IndexerRow) -> Source {
    let definition = &row.definition;
    match client_cache::indexer(row.id, &definition.implementation, &definition.settings) {
        Ok(indexer) => Source::of_indexer(row, &indexer),
        Err(_) => Source::of(row),
    }
}

/// Upstream's `ResolveDownloadClient`, the same way.
async fn download_client(
    pool: &PgPool,
    push: &ReleasePushResource,
) -> Result<Option<i32>, ApiError> {
    let all = downloads::download_clients(pool, denkeeper_profiles::Library::Series).await?;
    let name = push
        .download_client_name
        .as_deref()
        .filter(|name| !name.trim().is_empty());
    let by_id = push.download_client_id.filter(|id| *id > 0).map(|id| {
        all.iter()
            .find(|row| row.id == id)
            .map(|row| row.id)
            .ok_or(id)
    });
    let by_name = name.and_then(|name| {
        all.iter()
            .find(|row| row.definition.name.eq_ignore_ascii_case(name))
            .map(|row| row.id)
    });
    match (by_id, by_name) {
        (Some(Err(id)), _) => Err(ApiError::BadRequest(format!(
            "Download client with ID '{id}' could not be found"
        ))),
        (Some(Ok(by_id)), Some(by_name)) if by_id != by_name => Err(ApiError::BadRequest(format!(
            "Download client with name '{}' does not match download client with ID '{by_id}'",
            name.unwrap_or_default()
        ))),
        (Some(Ok(id)), _) | (None, Some(id)) => Ok(Some(id)),
        (None, None) => {
            if let Some(name) = name {
                tracing::warn!(
                    name,
                    "download client of a pushed release could not be found"
                );
            }
            Ok(None)
        }
    }
}

/// Judges the release as RSS sync would, then grabs or holds it.
async fn judge_and_process(
    pool: &PgPool,
    source: Source,
    release: ReleaseInfo,
    download_client_id: Option<i32>,
) -> Result<ReleaseDecision, ApiError> {
    let identities = library::series_identities(pool).await?;
    let queue = downloads::queue_downloads(pool).await?;
    let mut loaded = Vec::new();
    if let Some(series_id) = release_series(&identities, &release)
        && let Some(judge) = SeriesJudge::load(pool, series_id, &queue).await?
    {
        loaded.push(judge);
    }
    let judges: HashMap<i32, &SeriesJudge> =
        loaded.iter().map(|judge| (judge.info.id, judge)).collect();
    let context = DecisionContext {
        identities: &identities,
        target: None,
        judges: &judges,
        search: None,
        mode: Mode::Rss,
        pushed: true,
        now: Utc::now(),
        indexer_settings: denkeeper_db::client_settings::indexer_settings(pool).await?,
    };
    let decision = decide(&context, source, release);
    process_decisions(
        pool,
        vec![decision.clone()],
        &judges,
        ReleaseSource::ReleasePush,
        crate::search::release_search::DecisionOrder::Upstream,
        &std::collections::HashSet::new(),
        download_client_id,
    )
    .await?;
    Ok(decision)
}

/// 200 with the decision as a `ReleaseResource`; 400 when invalid or the
/// title can't be parsed.
pub async fn push(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<ReleaseResource>, ApiError> {
    let push: ReleasePushResource = read_body(&headers, &body, "release")?;
    tracing::info!(
        title = push.title.as_deref().unwrap_or_default(),
        url = push
            .download_url
            .as_deref()
            .or(push.magnet_url.as_deref())
            .unwrap_or_default(),
        "release pushed"
    );
    let (protocol, date) = validate(&push)?;
    let release = release(&push, protocol, date);
    let source = source(&api.pool, &push).await?;
    let download_client_id = download_client(&api.pool, &push).await?;
    let decision = {
        let _turn = PUSH.lock().await;
        judge_and_process(&api.pool, source, release, download_client_id).await?
    };
    if decision.parsed.is_none() {
        return Err(ApiError::Validation(vec![ValidationFailure::rule(
            "Title",
            "",
            "Unable to parse".to_owned(),
            json!(push.title),
        )]));
    }
    let views = if decision.episode_ids.is_empty() {
        Vec::new()
    } else {
        let filter = EpisodeFilter {
            episode_ids: Some(decision.episode_ids.clone()),
            ..EpisodeFilter::default()
        };
        library::episode_views(&api.pool, &filter).await?
    };
    Ok(Json(resource(&decision, &views, 1)))
}
