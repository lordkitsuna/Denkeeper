//! Grabbing a release (upstream's `DownloadService.DownloadReport` and
//! `TorrentClientBase.Download`): pick the client, hand it the torrent,
//! then record the grab: the tracked download and a `grabbed` history row
//! per episode, in one transaction (D8, D14). Seed goals come from the
//! indexer; clients of the same priority take turns (D25).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use denkeeper_db::blocklist::NewBlocklist;
use denkeeper_db::downloads::{self, DownloadClientRow, Grab};
use denkeeper_db::history::NewHistory;
use denkeeper_db::indexers;
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::{
    AddRequest, DownloadSource, SeedGoal, fetch_nzb, fetch_torrent, file_names_from_torrent,
    info_hash_from_magnet, info_hash_from_torrent, validate_nzb,
};
use denkeeper_indexers::NewznabSettings;
use denkeeper_parser::language::Language;
use serde_json::{Map, Value, json};

use denkeeper_notifications::{Event, Notice, NoticeDownload, NoticeRelease};

use crate::client_cache;
use crate::import::rejected_files;
use crate::notifications::notice_builder;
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
    pub source: ReleaseSource,
}

/// Upstream's `ReleaseSourceType`, kept in the grab's history data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseSource {
    Rss,
    Search,
    UserInvokedSearch,
    InteractiveSearch,
    /// `POST /api/v5/release/push` (D76).
    ReleasePush,
}

impl ReleaseSource {
    fn as_str(self) -> &'static str {
        match self {
            ReleaseSource::Rss => "Rss",
            ReleaseSource::Search => "Search",
            ReleaseSource::UserInvokedSearch => "UserInvokedSearch",
            ReleaseSource::InteractiveSearch => "InteractiveSearch",
            ReleaseSource::ReleasePush => "ReleasePush",
        }
    }
}

/// The client last used per protocol (upstream's `_lastUsedDownloadClient`,
/// a cache: after a restart the turns start again from the first).
fn last_used() -> &'static Mutex<HashMap<String, i32>> {
    static LAST: OnceLock<Mutex<HashMap<String, i32>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(HashMap::new()))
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
    Database(#[from] denkeeper_db::sqlx::Error),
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
    let title = crate::naming::clean_file_name(&release.title);
    let (source, hash, file_name) =
        if release.protocol == denkeeper_indexers::DownloadProtocol::Usenet {
            // Upstream's `UsenetClientBase.Download`: the NZB, checked.
            let file_name = format!("{title}.nzb");
            let url = release
                .download_url
                .as_deref()
                .filter(|url| !url.trim().is_empty())
                .ok_or_else(|| GrabError::Release("the release has no download URL".to_owned()))?;
            let data = fetch_nzb(url).await.map_err(GrabError::Release)?;
            validate_nzb(&file_name, &data).map_err(GrabError::Release)?;
            (DownloadSource::Nzb(data), String::new(), file_name)
        } else {
            // Upstream's `PreferTorrentFile`, asked of the first client (the
            // torrent blackhole; D82).
            let prefer_file = clients.first().is_some_and(|client| {
                client_cache::download_client(
                    client.id,
                    &client.definition.implementation,
                    &client.definition.settings,
                    client.definition.remove_completed_downloads,
                )
                .is_ok_and(|connection| connection.prefers_torrent_file())
            });
            let source = fetch_source(&request.decision, prefer_file).await?;
            let hash = match &source {
                DownloadSource::Magnet(url) => info_hash_from_magnet(url),
                DownloadSource::TorrentFile(data) => info_hash_from_torrent(data),
                DownloadSource::Nzb(_) => unreachable!("torrents only here"),
            }
            .map_err(|error| GrabError::Release(error.to_string()))?;
            if let DownloadSource::TorrentFile(data) = &source {
                check_torrent_files(pool, request, data, &hash).await?;
            }
            (source, hash, format!("{title}.torrent"))
        };
    let series_tag_labels = denkeeper_db::library::tags(pool)
        .await?
        .into_iter()
        .filter(|tag| request.series_tags.contains(&tag.id))
        .map(|tag| tag.label)
        .collect();
    let add = AddRequest {
        hash,
        source,
        recent: request.recent,
        seed: seed_goal(pool, &request.decision).await?,
        // Upstream's `{CleanFileName(title)}.torrent` or `.nzb`.
        file_name,
        series_tag_labels,
    };

    let mut failures = Vec::new();
    for client in &clients {
        let definition = &client.definition;
        let connection = match client_cache::download_client(
            client.id,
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
                if let Ok(mut last) = last_used().lock() {
                    last.insert(protocol.to_owned(), client.id);
                }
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

/// Upstream's `ValidateTorrentFileExtensions` (D95): a torrent file whose
/// files the indexer's `failDownloads` rejects is blocklisted (source
/// `TorrentFileValidation`) and not sent. A torrent whose file list
/// doesn't read goes on, as upstream.
async fn check_torrent_files(
    pool: &PgPool,
    request: &GrabRequest,
    data: &[u8],
    hash: &str,
) -> Result<(), GrabError> {
    let decision = &request.decision;
    let Some(indexer) = indexers::indexer(
        pool,
        denkeeper_profiles::Library::Series,
        decision.indexer_id,
    )
    .await?
    else {
        return Ok(());
    };
    let fail_downloads = rejected_files::fail_downloads(&indexer.definition.settings);
    if fail_downloads.is_empty() {
        return Ok(());
    }
    let names = match file_names_from_torrent(data) {
        Ok(names) => names,
        Err(error) => {
            tracing::warn!(title = %decision.release.title, %error, "torrent file list unreadable, skipping file extension check");
            return Ok(());
        }
    };
    let settings = crate::media_settings::media_management(pool).await?;
    let user_rejected = crate::media_settings::rejected_extensions(&settings);
    let Some(message) = rejected_files::torrent_rejection(&names, &fail_downloads, &user_rejected)
    else {
        return Ok(());
    };
    tracing::warn!(title = %decision.release.title, %message, "torrent rejected, blocklisting the release");
    let release = &decision.release;
    let parsed = decision.parsed.as_ref();
    let blocked = NewBlocklist {
        series_id: request.series_id,
        episode_ids: request.episode_ids.clone(),
        source_title: release.title.clone(),
        quality: parsed.map_or_else(|| json!({}), |parsed| json!(parsed.quality)),
        languages: if decision.languages.is_empty() {
            json!([Language::UNKNOWN])
        } else {
            json!(decision.languages)
        },
        published_date: Some(release.publish_date),
        size: Some(release.size),
        protocol: release.protocol.as_str().to_owned(),
        indexer: Some(decision.indexer.clone()),
        indexer_flags: release.indexer_flags.0,
        release_type: parsed.map(|parsed| {
            crate::import::import_download::release_type_name(parsed.release_type()).to_owned()
        }),
        message: Some(message.clone()),
        source: Some("TorrentFileValidation".to_owned()),
        torrent_info_hash: Some(hash.to_owned()),
    };
    let mut connection = pool.acquire().await?;
    blocked.insert(&mut connection).await?;
    Err(GrabError::Release(message))
}

/// Upstream's `GetDownloadClients`: the user's pick; else the indexer's
/// client; else enabled clients of the protocol, those sharing a tag with
/// the series if any do, else the untagged ones, by priority.
async fn candidate_clients(
    pool: &PgPool,
    request: &GrabRequest,
) -> Result<Vec<DownloadClientRow>, GrabError> {
    let all = downloads::download_clients(pool, denkeeper_profiles::Library::Series).await?;
    if let Some(id) = request.download_client_id {
        return match all.into_iter().find(|client| client.id == id) {
            Some(client) => Ok(vec![client]),
            None => Err(GrabError::Client(format!(
                "Download client {id} does not exist"
            ))),
        };
    }
    let protocol = request.decision.release.protocol.as_str();
    let indexer = indexers::indexer(
        pool,
        denkeeper_profiles::Library::Series,
        request.decision.indexer_id,
    )
    .await?;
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
    let last = last_used()
        .lock()
        .ok()
        .and_then(|last| last.get(protocol).copied());
    Ok(take_turns(chosen, last))
}

/// Upstream's round robin: among the first priority's clients, the first
/// after the one used last; the rest stay behind as fallbacks.
fn take_turns(mut sorted: Vec<DownloadClientRow>, last: Option<i32>) -> Vec<DownloadClientRow> {
    let Some(first) = sorted.first() else {
        return sorted;
    };
    let priority = first.definition.priority;
    let group = sorted
        .iter()
        .take_while(|client| client.definition.priority == priority)
        .count();
    if let Some(last) = last {
        let next = sorted[..group]
            .iter()
            .position(|client| client.id > last)
            .unwrap_or(0);
        sorted[..group].rotate_left(next);
    }
    sorted
}

/// Upstream's `SeedConfigProvider`: the indexer's seed ratio and time, the
/// season pack ones for a full season when the indexer says so.
async fn seed_goal(pool: &PgPool, decision: &ReleaseDecision) -> Result<SeedGoal, GrabError> {
    if decision.release.protocol != denkeeper_indexers::DownloadProtocol::Torrent {
        return Ok(SeedGoal::default());
    }
    let Some(row) = indexers::indexer(
        pool,
        denkeeper_profiles::Library::Series,
        decision.indexer_id,
    )
    .await?
    else {
        return Ok(SeedGoal::default());
    };
    let Ok(indexer) = client_cache::indexer(
        row.id,
        &row.definition.implementation,
        &row.definition.settings,
    ) else {
        return Ok(SeedGoal::default());
    };
    let full_season = decision
        .parsed
        .as_ref()
        .is_some_and(|parsed| parsed.full_season);
    Ok(seed_goal_of(indexer.settings(), full_season))
}

/// Season pack goal 1 is upstream's `UseSeasonPackSeedGoal`.
fn seed_goal_of(settings: &NewznabSettings, full_season: bool) -> SeedGoal {
    if full_season && settings.season_pack_seed_goal == 1 {
        SeedGoal {
            ratio: settings.season_pack_seed_ratio,
            idle_minutes: settings.season_pack_seed_time,
        }
    } else {
        SeedGoal {
            ratio: settings.seed_ratio,
            idle_minutes: settings.seed_time,
        }
    }
}

/// Upstream's choice for torrents: without `PreferTorrentFile` the magnet
/// when there is one, else the torrent file (following redirects, which
/// may end at a magnet); with it the file first, the magnet if that fails.
async fn fetch_source(
    decision: &ReleaseDecision,
    prefer_file: bool,
) -> Result<DownloadSource, GrabError> {
    let release = &decision.release;
    let download_url = release
        .download_url
        .as_deref()
        .filter(|url| !url.trim().is_empty());
    let magnet = release
        .magnet_url
        .as_deref()
        .or(download_url.filter(|url| url.starts_with("magnet:")));
    let file_url = download_url.filter(|url| !url.starts_with("magnet:"));
    if prefer_file && let Some(url) = file_url {
        match fetch_torrent(url).await {
            Ok(source) => return Ok(source),
            Err(error) if magnet.is_some() => {
                tracing::debug!(%error, "torrent file unavailable; using the magnet");
            }
            Err(error) => return Err(GrabError::Release(error)),
        }
    }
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
    // A blackhole gives no download id: nothing to track until its watch
    // folder shows the result (upstream records the grab only; D82).
    let tracked = !download_id.is_empty();
    if tracked {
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
    }
    let parsed = decision.parsed.as_ref();
    let quality = parsed.map_or_else(|| json!({}), |parsed| json!(parsed.quality));
    let languages = if decision.languages.is_empty() {
        json!([Language::UNKNOWN])
    } else {
        json!(decision.languages)
    };
    NewHistory {
        series_id: request.series_id,
        episode_ids: request.episode_ids.clone(),
        source_title: release.title.clone(),
        quality,
        languages,
        event_type: "grabbed",
        download_id: tracked.then(|| download_id.to_owned()),
        data: Value::Object(history_data(request, client)),
    }
    .insert(&mut transaction)
    .await?;
    let notice = grab_notice(&mut transaction, request, client, download_id).await?;
    notice_builder::queue(&mut transaction, &notice).await?;
    transaction.commit().await?;
    Ok(())
}

/// What connections are told about the grab (upstream's `GrabMessage`).
async fn grab_notice(
    connection: &mut denkeeper_db::sqlx::PgConnection,
    request: &GrabRequest,
    client: &DownloadClientRow,
    download_id: &str,
) -> Result<Notice, denkeeper_db::sqlx::Error> {
    let decision = &request.decision;
    let release = &decision.release;
    let parsed = decision.parsed.as_ref();
    let mut notice = notice_builder::series_notice(
        connection,
        Event::Grab,
        request.series_id,
        &request.episode_ids,
    )
    .await?;
    notice.release = Some(NoticeRelease {
        title: release.title.clone(),
        indexer: Some(decision.indexer.clone()),
        size: release.size,
        quality: parsed
            .map(|p| p.quality.quality.name.to_owned())
            .unwrap_or_default(),
        quality_version: parsed.map_or(1, |p| p.quality.revision.version),
        release_group: parsed.and_then(|p| p.release_group.clone()),
        custom_formats: decision
            .custom_formats
            .iter()
            .map(|(_, name)| name.clone())
            .collect(),
        custom_format_score: decision.custom_format_score,
        languages: parsed
            .map(|p| {
                p.languages
                    .iter()
                    .map(|l| json!({"id": l.id, "name": l.name}))
                    .collect()
            })
            .unwrap_or_default(),
    });
    notice.download = Some(NoticeDownload {
        client: Some(client.definition.name.clone()),
        client_type: Some(client.definition.implementation.clone()),
        download_id: Some(download_id.to_owned()).filter(|id| !id.is_empty()),
    });
    Ok(notice)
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
            denkeeper_indexers::DownloadProtocol::Usenet => "1".to_owned(),
            denkeeper_indexers::DownloadProtocol::Torrent => "2".to_owned(),
        }),
    );
    put("customFormatScore", Some("0".to_owned()));
    put("releaseSource", Some(request.source.as_str().to_owned()));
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

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_db::downloads::DownloadClientDefinition;

    fn client(id: i32, priority: i32) -> DownloadClientRow {
        DownloadClientRow {
            id,
            library: denkeeper_profiles::Library::Series,
            link_id: id,
            definition: DownloadClientDefinition {
                name: format!("client {id}"),
                implementation: "Transmission".to_owned(),
                config_contract: "TransmissionSettings".to_owned(),
                settings: Map::new(),
                enable: true,
                protocol: "torrent".to_owned(),
                priority,
                remove_completed_downloads: true,
                remove_failed_downloads: true,
                tags: Vec::new(),
            },
            polled_at: None,
            poll_error: None,
        }
    }

    fn ids(clients: &[DownloadClientRow]) -> Vec<i32> {
        clients.iter().map(|client| client.id).collect()
    }

    #[test]
    fn clients_of_the_first_priority_take_turns() {
        let sorted = || vec![client(1, 1), client(4, 1), client(7, 1), client(2, 5)];
        assert_eq!(ids(&take_turns(sorted(), None)), [1, 4, 7, 2], "first time");
        assert_eq!(ids(&take_turns(sorted(), Some(1))), [4, 7, 1, 2], "after 1");
        assert_eq!(
            ids(&take_turns(sorted(), Some(7))),
            [1, 4, 7, 2],
            "wraps around"
        );
        assert_eq!(
            ids(&take_turns(sorted(), Some(2))),
            [4, 7, 1, 2],
            "after a lower priority one"
        );
    }

    #[test]
    fn season_packs_use_their_own_seed_goal_when_asked() {
        let stored = serde_json::json!({"baseUrl": "http://127.0.0.1:1/", "apiKey": "k",
            "seedCriteria.seedRatio": 1.0, "seedCriteria.seedTime": 60,
            "seedCriteria.seasonPackSeedGoal": 1, "seedCriteria.seasonPackSeedRatio": 2.0,
            "seedCriteria.seasonPackSeedTime": 600});
        let settings = NewznabSettings::from_stored(
            denkeeper_indexers::Flavor::Torznab,
            stored.as_object().expect("object"),
        )
        .expect("settings");
        assert_eq!(
            seed_goal_of(&settings, false),
            SeedGoal {
                ratio: Some(1.0),
                idle_minutes: Some(60)
            }
        );
        assert_eq!(
            seed_goal_of(&settings, true),
            SeedGoal {
                ratio: Some(2.0),
                idle_minutes: Some(600)
            }
        );
    }
}
