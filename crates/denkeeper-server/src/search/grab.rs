//! Grabbing a release (upstream's `DownloadService.DownloadReport` and
//! `TorrentClientBase.Download`): pick the client, hand it the torrent,
//! then record the grab: the tracked download and a `grabbed` history row
//! per episode, in one transaction (D8, D14). Seed goals come from the
//! indexer; clients of the same priority take turns (D25).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use chrono::TimeDelta;
use denkeeper_db::blocklist::NewBlocklist;
use denkeeper_db::downloads::{self, DownloadClientRow, Grab};
use denkeeper_db::history::{HistoryEventType, NewHistory};
use denkeeper_db::indexers;
use denkeeper_db::library;
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::{
    AddRequest, DownloadSource, FetchError, SeedGoal, fetch_nzb, fetch_torrent,
    file_names_from_torrent, info_hash_from_magnet, info_hash_from_torrent, validate_nzb,
};
use denkeeper_indexers::{Indexer, NewznabSettings, ReleaseInfo};
use denkeeper_parser::language::Language;
use denkeeper_profiles::Library;
use serde_json::{Map, Value, json};

use denkeeper_notifications::{Event, Notice, NoticeDownload, NoticeRelease};

use crate::client_cache;
use crate::import::rejected_files;
use crate::notifications::notice_builder;
use crate::search::release_search::ReleaseDecision;

/// How recently an episode aired to use the client's recent priority
/// (upstream's `IsRecentEpisode`: the last 14 days).
pub const RECENT_EPISODE_WINDOW: TimeDelta = TimeDelta::days(14);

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
    /// The extra version grabbed for (D186); `None` for the main one.
    pub version_id: Option<i32>,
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
    pub(crate) fn as_str(self) -> &'static str {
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
    /// Fetching the release failed (upstream's `ReleaseDownloadException`, 409):
    /// the indexer may still have it.
    #[error("Getting release from indexer failed: {0}")]
    Release(String),
    /// The indexer no longer has the release: its torrent or NZB answered
    /// 404 or 410 (upstream's `ReleaseUnavailableException`, 409). Of the
    /// fetch failures, only this one drops a held release.
    #[error("Getting release from indexer failed: {0}")]
    Gone(String),
    /// No client to send it to, or every client refused it.
    #[error("{0}")]
    Client(String),
    /// Dry run mode (D178): planned on System > Dry Run, not sent.
    #[error("{}", crate::dry_run::NOT_DONE)]
    Planned,
    #[error(transparent)]
    Database(#[from] denkeeper_db::sqlx::Error),
}

/// Sends the release to a client and records the grab. Returns the
/// download id.
pub async fn grab(pool: &PgPool, request: &GrabRequest) -> Result<String, GrabError> {
    let release = &request.decision.release;
    // The same release queued for another version of the series (or the
    // main one), by its title, isn't sent again (D192), as for movies. By
    // its hash it is up to each client: one holding it would hand back
    // the download it has (`clients_free_for`).
    let tracked = library::series_tracked_downloads(pool, request.series_id).await?;
    if queued_for_another_version(
        &release.title,
        None,
        request.version_id,
        tracked.iter().map(VersionedDownload::from),
    ) {
        return Err(GrabError::Release(QUEUED_FOR_ANOTHER_VERSION.to_owned()));
    }
    let protocol = release.protocol.as_str();
    let clients = candidate_clients(pool, request).await?;
    if clients.is_empty() {
        return Err(GrabError::Client(format!(
            "No {protocol} download client available"
        )));
    }
    if crate::dry_run::active() {
        return Err(plan_grab(
            pool,
            Library::Series,
            release,
            &request.decision.indexer,
            &clients,
        )
        .await);
    }
    let (source, hash, file_name) = release_source(
        pool,
        request.decision.indexer_id,
        release,
        &clients,
        Library::Series,
    )
    .await?;
    ensure_hash_not_blocklisted(
        pool,
        release,
        request.source,
        request.decision.indexer_id,
        BlocklistOwner::Series(request.series_id),
        &hash,
    )
    .await?;
    if let DownloadSource::TorrentFile(data) = &source {
        check_torrent_files(pool, request, data, &hash).await?;
    }
    // Checked before anything is sent: a client holding the torrent for
    // another version would hand that download back (D192).
    let clients = clients_free_for(pool, clients, &hash, request.version_id).await?;
    if clients.is_empty() {
        return Err(GrabError::Release(ANOTHER_VERSION.to_owned()));
    }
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
    let (client, download_id) = send_release(&clients, Library::Series, release, &add).await?;
    record(pool, request, &client, &download_id).await?;
    Ok(download_id)
}

/// Dry run mode (D178): keeps the grab for System > Dry Run instead of
/// sending it; [`GrabError::Planned`] tells the caller nothing was sent,
/// so held releases stay held.
pub(crate) async fn plan_grab(
    pool: &PgPool,
    library: Library,
    release: &ReleaseInfo,
    indexer: &str,
    clients: &[DownloadClientRow],
) -> GrabError {
    let client = clients
        .first()
        .map_or("", |client| client.definition.name.as_str());
    let planned = crate::dry_run::Planned {
        library: Some(library),
        kind: crate::dry_run::PlannedKind::Grab,
        subject: &release.title,
        source: indexer,
        target: client,
    };
    crate::dry_run::plan(pool, &planned).await;
    GrabError::Planned
}

/// A client row's connection; a movie or music copy's settings are read
/// under Sonarr's names (D130, D177).
pub(crate) fn connect(
    client: &DownloadClientRow,
    library: Library,
) -> Result<denkeeper_download::DownloadClient, denkeeper_download::DownloadClientError> {
    let definition = &client.definition;
    let settings = match library {
        Library::Series => definition.settings.clone(),
        Library::Movies | Library::Music => {
            denkeeper_download::series_settings(&definition.settings)
        }
    };
    client_cache::download_client(
        client.id,
        &definition.implementation,
        &settings,
        definition.remove_completed_downloads,
    )
}

/// What to hand a client (upstream's `UsenetClientBase.Download` and
/// `TorrentClientBase.Download`): the NZB, checked; or the torrent's
/// magnet or file, by the first client's `PreferTorrentFile` (the torrent
/// blackhole; D82), with its info hash. Also the file name
/// (`{CleanFileName(title)}.torrent` or `.nzb`). A fetch from the
/// release's indexer `indexer_id` is recorded on its status, a failure as
/// a back-off (`indexer_health::record_fetch`).
pub(crate) async fn release_source(
    pool: &PgPool,
    indexer_id: i32,
    release: &ReleaseInfo,
    clients: &[DownloadClientRow],
    library: Library,
) -> Result<(DownloadSource, String, String), GrabError> {
    let fetched = Fetched { pool, indexer_id };
    let title = crate::naming::clean_file_name(&release.title);
    if release.protocol == denkeeper_indexers::DownloadProtocol::Usenet {
        let file_name = format!("{title}.nzb");
        let url = release
            .download_url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .ok_or_else(|| GrabError::Release("the release has no download URL".to_owned()))?;
        let data = fetched.record(fetch_nzb(url).await).await?;
        validate_nzb(&file_name, &data).map_err(GrabError::Release)?;
        return Ok((DownloadSource::Nzb(data), String::new(), file_name));
    }
    let prefer_file = clients.first().is_some_and(|client| {
        connect(client, library).is_ok_and(|connection| connection.prefers_torrent_file())
    });
    let source = fetch_source(fetched, release, prefer_file).await?;
    let hash = match &source {
        DownloadSource::Magnet(url) => info_hash_from_magnet(url),
        DownloadSource::TorrentFile(data) => info_hash_from_torrent(data),
        DownloadSource::Nzb(_) => unreachable!("torrents only here"),
    }
    .map_err(|error| GrabError::Release(error.to_string()))?;
    Ok((source, hash, format!("{title}.torrent")))
}

/// Hands the release to each client in turn until one takes it; that one
/// is the protocol's last used, per library. Returns it and the download
/// id.
pub(crate) async fn send_release(
    clients: &[DownloadClientRow],
    library: Library,
    release: &ReleaseInfo,
    add: &AddRequest,
) -> Result<(DownloadClientRow, String), GrabError> {
    let protocol = release.protocol.as_str();
    let mut failures = Vec::new();
    for client in clients {
        let definition = &client.definition;
        let connection = match connect(client, library) {
            Ok(connection) => connection,
            Err(error) => {
                failures.push(format!("{}: {error}", definition.name));
                continue;
            }
        };
        match connection.add(add).await {
            Ok(download_id) => {
                if let Ok(mut last) = last_used().lock() {
                    last.insert(turn_key(library, protocol), client.id);
                }
                tracing::info!(title = %release.title, client = %definition.name, %download_id, "release grabbed");
                return Ok((client.clone(), download_id));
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

/// Whose blocklist a grabbed torrent's hash is looked up in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlocklistOwner {
    Series(i32),
    Movie(i32),
    Artist(i32),
}

/// Upstream's `EnsureReleaseIsNotBlocklisted` (`TorrentClientBase`): a
/// torrent whose hash the indexer didn't give, so the decisions couldn't
/// check it, is refused once fetched when the hash is blocklisted for the
/// series, movie or artist and the indexer's "Reject Blocklisted Torrent
/// Hashes While Grabbing" is ticked. Never for an interactive search's
/// release, as upstream. `hash` is the fetched torrent's, empty for an NZB.
pub(crate) async fn ensure_hash_not_blocklisted(
    pool: &PgPool,
    release: &ReleaseInfo,
    source: ReleaseSource,
    indexer_id: i32,
    owner: BlocklistOwner,
    hash: &str,
) -> Result<(), GrabError> {
    let known = release
        .info_hash
        .as_deref()
        .is_some_and(|known| !known.trim().is_empty());
    if hash.is_empty() || known || source == ReleaseSource::InteractiveSearch {
        return Ok(());
    }
    let library = match owner {
        BlocklistOwner::Series(_) => Library::Series,
        BlocklistOwner::Movie(_) => Library::Movies,
        BlocklistOwner::Artist(_) => Library::Music,
    };
    let Some(indexer) = library_indexer(pool, library, indexer_id).await? else {
        return Ok(());
    };
    let settings = indexer.settings();
    if !settings.reject_blocklisted_torrent_hashes_while_grabbing {
        return Ok(());
    }
    let hashes: Vec<Option<String>> = match owner {
        BlocklistOwner::Series(id) => {
            let rows = denkeeper_db::blocklist::series_blocklist(pool, id).await?;
            rows.into_iter().map(|row| row.torrent_info_hash).collect()
        }
        BlocklistOwner::Movie(id) => {
            let rows = denkeeper_db::movies::movie_blocklist_of(pool, id).await?;
            rows.into_iter().map(|row| row.torrent_info_hash).collect()
        }
        BlocklistOwner::Artist(id) => {
            let rows = denkeeper_db::music::music_blocklist_of(pool, id).await?;
            rows.into_iter().map(|row| row.torrent_info_hash).collect()
        }
    };
    let blocklisted = hashes
        .iter()
        .flatten()
        .any(|blocked| blocked.eq_ignore_ascii_case(hash));
    if blocklisted {
        tracing::warn!(title = %release.title, hash, "torrent hash blocklisted, grab refused");
        return Err(GrabError::Release(
            "Release previously added to blocklist".to_owned(),
        ));
    }
    Ok(())
}

/// The library's indexer `indexer_id`, as searches build it, for its
/// settings; `None` when it's gone or its settings don't build.
pub(crate) async fn library_indexer(
    pool: &PgPool,
    library: Library,
    indexer_id: i32,
) -> Result<Option<Arc<Indexer>>, GrabError> {
    let Some(row) = indexers::indexer(pool, library, indexer_id).await? else {
        return Ok(None);
    };
    let definition = &row.definition;
    let built = match library {
        Library::Series => {
            client_cache::indexer(row.id, &definition.implementation, &definition.settings)
        }
        Library::Movies => {
            client_cache::movie_indexer(row.id, &definition.implementation, &definition.settings)
        }
        Library::Music => {
            client_cache::music_indexer(row.id, &definition.implementation, &definition.settings)
        }
    };
    Ok(built.ok())
}

/// Each library's clients take turns among themselves.
fn turn_key(library: Library, protocol: &str) -> String {
    match library {
        Library::Series => protocol.to_owned(),
        Library::Movies => format!("movies:{protocol}"),
        Library::Music => format!("music:{protocol}"),
    }
}

/// Upstream's `EnsureTorrentDoesNotContainRejectedFiles` (D95): when the
/// indexer's "Reject Torrent Files with Blocked Extensions" is ticked, a
/// torrent file whose files the indexer's `failDownloads` rejects is
/// blocklisted (source `TorrentFileValidation`) and not sent. A torrent
/// whose file list doesn't read goes on, as upstream.
async fn check_torrent_files(
    pool: &PgPool,
    request: &GrabRequest,
    data: &[u8],
    hash: &str,
) -> Result<(), GrabError> {
    let decision = &request.decision;
    let Some(built) = library_indexer(pool, Library::Series, decision.indexer_id).await? else {
        return Ok(());
    };
    let settings = built.settings();
    if !settings.reject_torrent_files_with_blocked_extensions_while_grabbing {
        return Ok(());
    }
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

async fn candidate_clients(
    pool: &PgPool,
    request: &GrabRequest,
) -> Result<Vec<DownloadClientRow>, GrabError> {
    choose_clients(
        pool,
        Library::Series,
        request.download_client_id,
        request.decision.release.protocol.as_str(),
        request.decision.indexer_id,
        &request.series_tags,
    )
    .await
}

/// Upstream's `GetDownloadClients` over one library's clients: the
/// user's pick; else the indexer's client; else enabled clients of the
/// protocol, those sharing a tag with the series or movie if any do, else
/// the untagged ones, by priority.
pub(crate) async fn choose_clients(
    pool: &PgPool,
    library: Library,
    picked: Option<i32>,
    protocol: &str,
    indexer_id: i32,
    tags: &[i32],
) -> Result<Vec<DownloadClientRow>, GrabError> {
    let all = downloads::download_clients(pool, library).await?;
    if let Some(id) = picked {
        return match all.into_iter().find(|client| client.id == id) {
            Some(client) => Ok(vec![client]),
            None => Err(GrabError::Client(format!(
                "Download client {id} does not exist"
            ))),
        };
    }
    let indexer = indexers::indexer(pool, library, indexer_id).await?;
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
        .filter(|client| client.definition.tags.iter().any(|tag| tags.contains(tag)))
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
        .and_then(|last| last.get(&turn_key(library, protocol)).copied());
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
    fetched: Fetched<'_>,
    release: &ReleaseInfo,
    prefer_file: bool,
) -> Result<DownloadSource, GrabError> {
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
            Ok(source) => return fetched.record(Ok(source)).await,
            Err(error) if magnet.is_some() => {
                tracing::debug!(%error, "torrent file unavailable; using the magnet");
            }
            Err(error) => return fetched.record(Err(error)).await,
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
    fetched.record(fetch_torrent(url).await).await
}

/// Where a grab's fetches from the indexer are recorded.
#[derive(Clone, Copy)]
struct Fetched<'a> {
    pool: &'a PgPool,
    indexer_id: i32,
}

impl Fetched<'_> {
    /// Records a fetch's outcome on the indexer's status and gives it as
    /// the grab's.
    async fn record<T>(self, outcome: Result<T, FetchError>) -> Result<T, GrabError> {
        crate::search::indexer_health::record_fetch(
            self.pool,
            self.indexer_id,
            outcome.as_ref().map(|_| ()),
        )
        .await;
        outcome.map_err(fetch_failure)
    }
}

/// A failed fetch as a grab's failure: gone for good, or perhaps not.
fn fetch_failure(error: FetchError) -> GrabError {
    match error {
        FetchError::Gone(message) => GrabError::Gone(message),
        FetchError::TooManyRequests { message, .. } | FetchError::Failed(message) => {
            GrabError::Release(message)
        }
    }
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
        // A client answers a second add of a release it holds with the
        // same download (Transmission's duplicate): one still there stays
        // whose it was, never moved between versions (D192).
        let recorded =
            library::recorded_series_download(&mut transaction, client.id, download_id).await?;
        if held_for_another_version(recorded, request.version_id) {
            return Err(GrabError::Release(ANOTHER_VERSION.to_owned()));
        }
        let tracked_id = downloads::record_grab(
            &mut transaction,
            &Grab {
                download_client_id: client.id,
                download_id: download_id.to_owned(),
                protocol: release.protocol,
                title: release.title.clone(),
                indexer: decision.indexer.clone(),
                series_id: request.series_id,
                episode_ids: request.episode_ids.clone(),
                ambiguous: decision.ambiguous && !request.declared,
            },
        )
        .await?;
        // A main grab clears a link a gone download had, as a version's
        // sets it (D192).
        library::link_series_download_version(&mut transaction, tracked_id, request.version_id)
            .await?;
    }
    let parsed = decision.parsed.as_ref();
    let quality = parsed.map_or_else(|| json!({}), |parsed| json!(parsed.quality));
    let languages = if decision.languages.is_empty() {
        json!([Language::UNKNOWN])
    } else {
        json!(decision.languages)
    };
    let history_ids = NewHistory {
        series_id: request.series_id,
        episode_ids: request.episode_ids.clone(),
        source_title: release.title.clone(),
        quality,
        languages,
        event_type: HistoryEventType::Grabbed,
        download_id: tracked.then(|| download_id.to_owned()),
        data: Value::Object(history_data(request, client)),
    }
    .insert_ids(&mut transaction)
    .await?;
    if let Some(version) = request.version_id {
        library::link_series_history_version(&mut *transaction, &history_ids, version).await?;
    }
    let notice = grab_notice(&mut transaction, request, client, download_id).await?;
    notice_builder::queue(&mut transaction, &notice).await?;
    transaction.commit().await?;
    Ok(())
}

/// Why a grab of a release queued for another version of the series is
/// refused (D192).
const QUEUED_FOR_ANOTHER_VERSION: &str =
    "Release is already in the queue for another version of the series";

/// One of an item's tracked downloads, as D192's "another version" rule
/// reads it, for the series and the movies alike.
#[derive(Debug, Clone, Copy)]
pub struct VersionedDownload<'a> {
    /// The client's title.
    pub title: &'a str,
    /// The release title it was grabbed as.
    pub matched_title: Option<&'a str>,
    pub download_id: &'a str,
    /// `None` for the main version's.
    pub version_id: Option<i32>,
}

impl<'a> From<&'a library::TrackedSeriesDownload> for VersionedDownload<'a> {
    fn from(download: &'a library::TrackedSeriesDownload) -> Self {
        Self {
            title: &download.title,
            matched_title: download.matched_title.as_deref(),
            download_id: &download.download_id,
            version_id: download.version_id,
        }
    }
}

/// D192: whether the release (its title and, for a torrent, its info
/// hash) is one of `tracked`, an item's downloads, for another version
/// than `version` (`None`: the main one). Titles (the client's or the
/// matched one) and hashes compare without case; an empty hash matches
/// nothing.
#[must_use]
pub fn queued_for_another_version<'a>(
    title: &str,
    info_hash: Option<&str>,
    version: Option<i32>,
    tracked: impl IntoIterator<Item = VersionedDownload<'a>>,
) -> bool {
    tracked
        .into_iter()
        .filter(|download| download.version_id != version)
        .any(|download| {
            download.title.eq_ignore_ascii_case(title)
                || download
                    .matched_title
                    .is_some_and(|matched| matched.eq_ignore_ascii_case(title))
                || info_hash.is_some_and(|hash| {
                    !hash.is_empty() && download.download_id.eq_ignore_ascii_case(hash)
                })
        })
}

/// Why a grab is refused when every client holds the torrent for another
/// version (D192). Not a client failure: that would hold the release as
/// `downloadClientUnavailable` and send it again at every pass.
const ANOTHER_VERSION: &str = "The download client already holds this release for another version";

/// `clients` without those holding the torrent `hash` for another version
/// than `version_id`: a torrent client answers a second add of a torrent
/// it has with the download already there (its id is the hash, upper
/// case, in every torrent client), which would then be refused once
/// recorded, after being sent. An NZB (no hash) gets a new job, so no
/// client is left out for it. The check after the send stays, for a
/// download tracked meanwhile.
async fn clients_free_for(
    pool: &PgPool,
    clients: Vec<DownloadClientRow>,
    hash: &str,
    version_id: Option<i32>,
) -> Result<Vec<DownloadClientRow>, GrabError> {
    if hash.is_empty() {
        return Ok(clients);
    }
    let download_id = hash.to_uppercase();
    let mut connection = pool.acquire().await?;
    let mut free = Vec::with_capacity(clients.len());
    for client in clients {
        let recorded =
            library::recorded_series_download(&mut connection, client.id, &download_id).await?;
        if !held_for_another_version(recorded, version_id) {
            free.push(client);
        }
    }
    Ok(free)
}

/// The client's download a grab got back is still there and another
/// version's (or the main one's, for a version's grab): recording the
/// grab would move it (D192). A gone one starts again for the grab.
fn held_for_another_version(
    recorded: Option<library::RecordedSeriesDownload>,
    version_id: Option<i32>,
) -> bool {
    recorded.is_some_and(|recorded| recorded.present && recorded.version_id != version_id)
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
        indexer_flags: Vec::new(),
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

    #[test]
    fn a_held_download_stays_whose_it_was() {
        let recorded = |present: bool, version_id: Option<i32>| {
            Some(library::RecordedSeriesDownload {
                tracked_download_id: 1,
                present,
                version_id,
            })
        };
        assert!(!held_for_another_version(None, Some(3)), "a new download");
        assert!(
            !held_for_another_version(recorded(true, Some(3)), Some(3)),
            "the same version's again"
        );
        assert!(
            !held_for_another_version(recorded(true, None), None),
            "the main version's again"
        );
        assert!(
            held_for_another_version(recorded(true, None), Some(3)),
            "the main's, refused to a version"
        );
        assert!(
            held_for_another_version(recorded(true, Some(3)), None),
            "a version's, refused to the main one"
        );
        assert!(
            held_for_another_version(recorded(true, Some(3)), Some(4)),
            "another version's"
        );
        assert!(
            !held_for_another_version(recorded(false, Some(3)), None),
            "a gone one starts again for the grab"
        );
    }
}
