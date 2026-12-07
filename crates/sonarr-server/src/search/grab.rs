//! Grabbing a release (upstream's `DownloadService.DownloadReport` and
//! `TorrentClientBase.Download`): pick the client, hand it the torrent,
//! then record the grab: the tracked download and a `grabbed` history row
//! per episode, in one transaction (D8, D14).

use serde_json::{Map, Value, json};
use sonarr_db::downloads::{self, DownloadClientRow, Grab};
use sonarr_db::history::NewHistory;
use sonarr_db::indexers;
use sonarr_db::sqlx::PgPool;
use sonarr_download::{
    AddRequest, DownloadClient, DownloadSource, fetch_torrent, info_hash_from_magnet,
    info_hash_from_torrent,
};
use sonarr_parser::language::Language;

use crate::search::release_search::ReleaseDecision;

/// What to grab and what it holds.
#[derive(Debug, Clone)]
pub struct GrabRequest {
    pub decision: ReleaseDecision,
    pub series_id: i32,
    /// In release order.
    pub episode_ids: Vec<i32>,
    /// The user said what the release holds (D14's declared contents).
    pub declared: bool,
    /// The client the user picked, else chosen as upstream.
    pub download_client_id: Option<i32>,
    /// The series' tags, for choosing a client.
    pub series_tags: Vec<i32>,
    /// Any episode aired in the last 14 days (the client's recent priority).
    pub recent: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum GrabError {
    /// Fetching the release failed (upstream's `ReleaseDownloadException`, 409).
    #[error("Getting release from indexer failed: {0}")]
    Release(String),
    /// No client to send it to, or every client refused it.
    #[error("{0}")]
    Client(String),
    #[error(transparent)]
    Database(#[from] sonarr_db::sqlx::Error),
}

/// Sends the release to a client and records the grab. Returns the
/// download id.
pub async fn grab(pool: &PgPool, request: &GrabRequest) -> Result<String, GrabError> {
    let release = &request.decision.release;
    let protocol = release.protocol.as_str();
    let clients = candidate_clients(pool, request).await?;
    if clients.is_empty() {
        return Err(GrabError::Client(format!(
            "No {protocol} download client available"
        )));
    }
    let source = fetch_source(&request.decision).await?;
    let hash = match &source {
        DownloadSource::Magnet(url) => info_hash_from_magnet(url),
        DownloadSource::TorrentFile(data) => info_hash_from_torrent(data),
    }
    .map_err(|error| GrabError::Release(error.to_string()))?;
    let add = AddRequest {
        hash,
        source,
        recent: request.recent,
    };

    let mut failures = Vec::new();
    for client in &clients {
        let definition = &client.definition;
        let connection = match DownloadClient::new(
            &definition.implementation,
            &definition.settings,
            definition.remove_completed_downloads,
        ) {
            Ok(connection) => connection,
            Err(error) => {
                failures.push(format!("{}: {error}", definition.name));
                continue;
            }
        };
        match connection.add(&add).await {
            Ok(download_id) => {
                record(pool, request, client, &download_id).await?;
                tracing::info!(title = %release.title, client = %definition.name, %download_id, "release grabbed");
                return Ok(download_id);
            }
            Err(error) => {
                tracing::warn!(client = %definition.name, %error, "download client refused the release");
                failures.push(format!("{}: {error}", definition.name));
            }
        }
    }
    Err(GrabError::Client(format!(
        "All '{protocol}' download clients failed: {}",
        failures.join("; ")
    )))
}

/// Upstream's `GetDownloadClients`: the user's pick; else the indexer's
/// client; else enabled clients of the protocol, those sharing a tag with
/// the series if any do, else the untagged ones, by priority.
async fn candidate_clients(
    pool: &PgPool,
    request: &GrabRequest,
) -> Result<Vec<DownloadClientRow>, GrabError> {
    let all = downloads::download_clients(pool).await?;
    if let Some(id) = request.download_client_id {
        return match all.into_iter().find(|client| client.id == id) {
            Some(client) => Ok(vec![client]),
            None => Err(GrabError::Client(format!(
                "Download client {id} does not exist"
            ))),
        };
    }
    let protocol = request.decision.release.protocol.as_str();
    let indexer = indexers::indexer(pool, request.decision.indexer_id).await?;
    if let Some(id) = indexer.and_then(|indexer| indexer.definition.download_client_id) {
        let chosen: Vec<DownloadClientRow> = all
            .into_iter()
            .filter(|client| {
                client.id == id
                    && client.definition.enable
                    && client.definition.protocol == protocol
            })
            .collect();
        if chosen.is_empty() {
            return Err(GrabError::Client(
                "Indexer specified download client is not available".to_owned(),
            ));
        }
        return Ok(chosen);
    }
    let available: Vec<DownloadClientRow> = all
        .into_iter()
        .filter(|client| client.definition.enable && client.definition.protocol == protocol)
        .collect();
    let tagged: Vec<DownloadClientRow> = available
        .iter()
        .filter(|client| {
            client
                .definition
                .tags
                .iter()
                .any(|tag| request.series_tags.contains(tag))
        })
        .cloned()
        .collect();
    let mut chosen = if tagged.is_empty() {
        available
            .into_iter()
            .filter(|client| client.definition.tags.is_empty())
            .collect()
    } else {
        tagged
    };
    chosen.sort_by_key(|client| (client.definition.priority, client.id));
    Ok(chosen)
}

/// Upstream's choice for torrents without `PreferTorrentFile`: the magnet
/// when there is one, else the torrent file (following redirects, which
/// may end at a magnet).
async fn fetch_source(decision: &ReleaseDecision) -> Result<DownloadSource, GrabError> {
    let release = &decision.release;
    let download_url = release
        .download_url
        .as_deref()
        .filter(|url| !url.trim().is_empty());
    let magnet = release
        .magnet_url
        .as_deref()
        .or(download_url.filter(|url| url.starts_with("magnet:")));
    if let Some(magnet) = magnet {
        return Ok(DownloadSource::Magnet(magnet.to_owned()));
    }
    let Some(url) = download_url else {
        return Err(GrabError::Release(
            "the release has no download URL".to_owned(),
        ));
    };
    fetch_torrent(url).await.map_err(GrabError::Release)
}

/// The tracked download and the history rows, together.
async fn record(
    pool: &PgPool,
    request: &GrabRequest,
    client: &DownloadClientRow,
    download_id: &str,
) -> Result<(), GrabError> {
    let decision = &request.decision;
    let release = &decision.release;
    let mut transaction = pool.begin().await?;
    downloads::record_grab(
        &mut transaction,
        &Grab {
            download_client_id: client.id,
            download_id: download_id.to_owned(),
            protocol: release.protocol.as_str().to_owned(),
            title: release.title.clone(),
            indexer: decision.indexer.clone(),
            series_id: request.series_id,
            episode_ids: request.episode_ids.clone(),
            ambiguous: decision.ambiguous && !request.declared,
        },
    )
    .await?;
    let parsed = decision.parsed.as_ref();
    let quality = parsed.map_or_else(|| json!({}), |parsed| json!(parsed.quality));
    let languages = match parsed.map(|parsed| parsed.languages.clone()) {
        Some(languages) if !languages.is_empty() => json!(languages),
        _ => json!([Language::UNKNOWN]),
    };
    NewHistory {
        series_id: request.series_id,
        episode_ids: request.episode_ids.clone(),
        source_title: release.title.clone(),
        quality,
        languages,
        event_type: "grabbed",
        download_id: Some(download_id.to_owned()),
        data: Value::Object(history_data(request, client)),
    }
    .insert(&mut transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

/// Upstream's grabbed history data, camelCase as the API shows it.
fn history_data(request: &GrabRequest, client: &DownloadClientRow) -> Map<String, Value> {
    let decision = &request.decision;
    let release = &decision.release;
    let age = chrono::Utc::now() - release.publish_date;
    let mut data = Map::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            data.insert(key.to_owned(), Value::String(value));
        }
    };
    put("indexer", Some(decision.indexer.clone()));
    put("nzbInfoUrl", release.info_url.clone());
    put(
        "releaseGroup",
        decision
            .parsed
            .as_ref()
            .and_then(|parsed| parsed.release_group.clone()),
    );
    put("age", Some(age.num_days().to_string()));
    put(
        "ageHours",
        Some(format!("{}", age.num_seconds() as f64 / 3600.0)),
    );
    put(
        "ageMinutes",
        Some(format!("{}", age.num_seconds() as f64 / 60.0)),
    );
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
    put("tvdbId", Some(release.tvdb_id.to_string()));
    put("tvRageId", Some(release.tvrage_id.to_string()));
    put("imdbId", release.imdb_id.clone());
    put(
        "protocol",
        Some(match release.protocol {
            sonarr_indexers::DownloadProtocol::Usenet => "1".to_owned(),
            sonarr_indexers::DownloadProtocol::Torrent => "2".to_owned(),
        }),
    );
    put("customFormatScore", Some("0".to_owned()));
    put("releaseSource", Some("InteractiveSearch".to_owned()));
    put("indexerFlags", Some(release.indexer_flags.0.to_string()));
    put(
        "releaseType",
        decision
            .parsed
            .as_ref()
            .map(|parsed| format!("{:?}", parsed.release_type())),
    );
    put("torrentInfoHash", release.info_hash.clone());
    // D14: the episodes came from the user, not from matching.
    put("declared", request.declared.then(|| "true".to_owned()));
    data
}
