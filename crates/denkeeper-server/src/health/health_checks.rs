//! Upstream's health checks (`NzbDrone.Core/HealthCheck/Checks`), the ones
//! whose data Denkeeper has. Upstream keeps results in memory and reruns
//! checks on events and every six hours; here the checks read stored
//! state (the last download poll, indexer back-off, the root folders on
//! disk), so `GET /api/v5/health` runs them all on each request and is
//! never stale. The proxy check alone reaches out, to the proxy itself,
//! and keeps its answer five minutes (`proxy_probe`). The movies' report (`GET /api/v3/health`) runs them over
//! the movies' root folders, clients and indexers, with Radarr's own
//! checks (D168); the music's (`GET /api/v1/health`) over the music's,
//! with Lidarr's (D177).

use chrono::{DateTime, Duration, Utc};
use denkeeper_api::HealthResource;
use denkeeper_db::sqlx::PgPool;
use denkeeper_profiles::Library;
use serde_json::{Value, json};

use crate::disk;
use crate::health::proxy_probe;
use crate::health::proxy_probe::ProxyProblem;

/// Upstream's `ApiKeyValidationCheck.MinimumLength`.
const MINIMUM_API_KEY_LENGTH: usize = 20;
const APP_NAME: &str = "Denkeeper";

/// A failing check. Passing checks aren't listed, as upstream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthIssue {
    pub source: &'static str,
    pub kind: IssueKind,
    /// One of API v5's `HealthCheckReason` values.
    pub reason: &'static str,
    pub message: String,
    /// The fragment of upstream's wiki page (`#missing-root-folder`).
    pub wiki_fragment: &'static str,
    /// Whose wiki: `sonarr`, `radarr` in the movies' report, `lidarr`
    /// in the music's.
    pub wiki_app: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueKind {
    Warning,
    Error,
}

impl HealthIssue {
    fn new(
        source: &'static str,
        kind: IssueKind,
        reason: &'static str,
        message: String,
        wiki_fragment: &'static str,
    ) -> Self {
        Self {
            source,
            kind,
            reason,
            message,
            wiki_fragment,
            wiki_app: "sonarr",
        }
    }

    fn wiki_url(&self) -> String {
        format!(
            "https://wiki.servarr.com/{}/system{}",
            self.wiki_app, self.wiki_fragment
        )
    }

    /// Radarr's v3 and Lidarr's v1 `HealthResource` (no reason).
    #[must_use]
    pub fn radarr_resource(&self) -> Value {
        json!({
            "id": 0,
            "source": self.source,
            "type": match self.kind {
                IssueKind::Warning => "warning",
                IssueKind::Error => "error",
            },
            "message": self.message,
            "wikiUrl": self.wiki_url(),
        })
    }

    #[must_use]
    pub fn resource(&self) -> HealthResource {
        HealthResource {
            id: 0,
            source: self.source.to_owned(),
            kind: match self.kind {
                IssueKind::Warning => "warning",
                IssueKind::Error => "error",
            }
            .to_owned(),
            reason: self.reason.to_owned(),
            message: self.message.clone(),
            wiki_url: self.wiki_url(),
        }
    }
}

/// A root folder holding series, as found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootFolderState {
    pub path: String,
    pub exists: bool,
    pub empty: bool,
    /// The filesystem it's on (`st_dev`), where readable.
    pub device: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientState {
    pub name: String,
    pub enabled: bool,
    /// The last poll's error, if it failed.
    pub poll_error: Option<String>,
    /// What the poll last read of its folders (migration 26), if anything.
    pub folders: Option<FolderState>,
}

/// A client's folders as the poll stored them, and the filesystem of the
/// completed one as seen from here.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderState {
    pub completed: Option<String>,
    pub incomplete: Option<String>,
    /// Other categories' downloads in `completed`.
    pub foreign: Vec<String>,
    pub completed_device: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexerState {
    pub name: String,
    pub rss: bool,
    pub automatic_search: bool,
    pub interactive_search: bool,
    /// Backed off until then (D26).
    pub disabled_till: Option<DateTime<Utc>>,
    pub initial_failure: Option<DateTime<Utc>>,
    /// Why it rests: the last failed request's error (D191).
    pub last_failure: Option<String>,
}

impl IndexerState {
    /// Its name, with why it rests when that is known (D191; Sonarr
    /// #6836): `Jackett (HTTP 503: down)`. The reason's own parentheses
    /// become brackets, so [`dismissal_message`] can leave it out.
    fn named_with_reason(&self) -> String {
        match &self.last_failure {
            Some(reason) => format!(
                "{} ({})",
                self.name,
                reason.replace('(', "[").replace(')', "]")
            ),
            None => self.name.clone(),
        }
    }

    fn enabled(&self) -> bool {
        self.rss || self.automatic_search || self.interactive_search
    }

    fn blocked(&self, now: DateTime<Utc>) -> bool {
        self.disabled_till.is_some_and(|till| till > now)
    }
}

/// Everything the checks read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthInput {
    /// Whose report: the movies' and the music's leave out the shows'
    /// empty root folder warning (Radarr and Lidarr have none) and add
    /// their own checks.
    pub library: Library,
    pub now: DateTime<Utc>,
    pub api_key_length: usize,
    /// Root folders holding series.
    pub root_folders: Vec<RootFolderState>,
    /// Every root folder the user added.
    pub stored_root_folders: Vec<String>,
    pub clients: Vec<ClientState>,
    pub indexers: Vec<IndexerState>,
    /// Why backups can't include the database dump they're set to
    /// include (D60).
    pub backup_dump_problem: Option<String>,
    /// Why the database dump staged for this start wasn't restored (D61).
    pub backup_restore_problem: Option<String>,
    /// Movies TMDB no longer has, as `Title (tmdbid N)`.
    pub removed_movies: Vec<String>,
    /// Artists MusicBrainz no longer has, as `Name (mbid M)`.
    pub removed_artists: Vec<String>,
    /// Collections' root folders that are missing, unknown or invalid,
    /// with the collections' titles.
    pub missing_collection_roots: Vec<(String, Vec<String>)>,
    /// The command queue paused on System > Tasks (D191).
    pub tasks_paused: bool,
    /// The recycle bin folder as set (blank: none). One bin serves every
    /// library.
    pub recycle_bin: String,
    /// A probe file couldn't be written in the recycle bin; false when no
    /// bin is set.
    pub recycle_bin_unwritable: bool,
    /// Finished downloads are imported on their own (upstream's
    /// `EnableCompletedDownloadHandling`, one setting for every library).
    pub completed_download_handling: bool,
    /// Why the proxy the general settings turn on can't be used
    /// ([`proxy_probe`]); `None` when it can or none is on.
    pub proxy_problem: Option<ProxyProblem>,
    /// The library's downloads waiting for removal longer than
    /// [`WAITING_TOO_LONG`](crate::downloads::awaiting_removal::WAITING_TOO_LONG),
    /// by title.
    pub waiting_for_removal: Vec<String>,
}

/// Every failing check, in upstream's order.
#[must_use]
pub fn run_checks(input: &HealthInput) -> Vec<HealthIssue> {
    [
        api_key_check(input),
        download_client_check(input),
        import_mechanism_check(input),
        indexer_rss_check(input),
        indexer_search_check(input),
        indexer_status_check(input),
        proxy_check(input),
        recycling_bin_check(input),
        root_folder_check(input),
        collection_root_folder_check(input),
        removed_movie_check(input),
        removed_artist_check(input),
        download_client_root_folder_check(input),
        download_folder_shared_check(input),
        incomplete_folder_check(input),
        download_filesystem_check(input),
        backup_dump_check(input),
        backup_restore_check(input),
        tasks_paused_check(input),
        waiting_for_removal_check(input),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn api_key_check(input: &HealthInput) -> Option<HealthIssue> {
    (input.api_key_length < MINIMUM_API_KEY_LENGTH).then(|| {
        HealthIssue::new(
            "ApiKeyValidationCheck",
            IssueKind::Warning,
            "minimumApiKeyLength",
            format!(
                "Please update your API key to be at least {MINIMUM_API_KEY_LENGTH} characters long. You can do this via settings or the config file"
            ),
            "#please-update-your-api-key-to-be-at-least-20-characters-long-you-can-do-this-via-settings-or-the-config-file",
        )
    })
}

/// Upstream asks each client for its items; the download poll does that
/// every minute, so its last error stands in.
fn download_client_check(input: &HealthInput) -> Option<HealthIssue> {
    let enabled: Vec<&ClientState> = input.clients.iter().filter(|c| c.enabled).collect();
    if enabled.is_empty() {
        return Some(HealthIssue::new(
            "DownloadClientCheck",
            IssueKind::Warning,
            "downloadClientCheckNoneAvailable",
            "No download client is available".to_owned(),
            "#no-download-client-is-available",
        ));
    }
    enabled.iter().find_map(|client| {
        client.poll_error.as_ref().map(|error| {
            HealthIssue::new(
                "DownloadClientCheck",
                IssueKind::Error,
                "downloadClientCheckUnableToCommunicate",
                format!("Unable to communicate with {}. {error}", client.name),
                "#unable-to-communicate-with-download-client",
            )
        })
    })
}

/// Upstream's `ImportMechanismCheck`: completed download handling off.
/// Sonarr's migration helper for a setting never saved isn't ported: the
/// setting here always has a value (on unless turned off), as in Radarr
/// and Lidarr, which have only this warning.
fn import_mechanism_check(input: &HealthInput) -> Option<HealthIssue> {
    (!input.completed_download_handling).then(|| {
        HealthIssue::new(
            "ImportMechanismCheck",
            IssueKind::Warning,
            "importMechanismHandlingDisabled",
            "Enable Completed Download Handling".to_owned(),
            "#completed-download-handling-is-disabled",
        )
    })
}

fn indexer_rss_check(input: &HealthInput) -> Option<HealthIssue> {
    let rss: Vec<&IndexerState> = input.indexers.iter().filter(|i| i.rss).collect();
    if rss.is_empty() {
        return Some(HealthIssue::new(
            "IndexerRssCheck",
            IssueKind::Error,
            "indexerRssNoIndexersEnabled",
            format!(
                "No indexers available with RSS sync enabled, {APP_NAME} will not grab new releases automatically"
            ),
            "#no-indexers-available-with-rss-sync-enabled-sonarr-will-not-grab-new-releases-automatically",
        ));
    }
    rss.iter().all(|i| i.blocked(input.now)).then(|| {
        HealthIssue::new(
            "IndexerRssCheck",
            IssueKind::Warning,
            "indexerRssNoIndexersAvailable",
            "All rss-capable indexers are temporarily unavailable due to recent indexer errors"
                .to_owned(),
            "#indexers-are-unavailable-due-to-failures",
        )
    })
}

fn indexer_search_check(input: &HealthInput) -> Option<HealthIssue> {
    let automatic: Vec<&IndexerState> = input
        .indexers
        .iter()
        .filter(|i| i.automatic_search)
        .collect();
    if automatic.is_empty() {
        return Some(HealthIssue::new(
            "IndexerSearchCheck",
            IssueKind::Warning,
            "indexerSearchNoAutomatic",
            format!(
                "No indexers available with Automatic Search enabled, {APP_NAME} will not provide any automatic search results"
            ),
            "#no-indexers-available-with-automatic-search-enabled-sonarr-will-not-provide-any-automatic-search-results",
        ));
    }
    if !input.indexers.iter().any(|i| i.interactive_search) {
        return Some(HealthIssue::new(
            "IndexerSearchCheck",
            IssueKind::Warning,
            "indexerSearchNoInteractive",
            format!(
                "No indexers available with Interactive Search enabled, {APP_NAME} will not provide any interactive search results"
            ),
            "#no-indexers-available-with-interactive-search-enabled",
        ));
    }
    automatic.iter().all(|i| i.blocked(input.now)).then(|| {
        HealthIssue::new(
            "IndexerSearchCheck",
            IssueKind::Warning,
            "indexerSearchNoAvailableIndexers",
            "All search-capable indexers are temporarily unavailable due to recent indexer errors"
                .to_owned(),
            "#indexers-are-unavailable-due-to-failures",
        )
    })
}

/// Backed-off indexers whose trouble began in the last six hours, as
/// upstream (older back-offs are `IndexerLongTermStatusCheck`'s).
fn indexer_status_check(input: &HealthInput) -> Option<HealthIssue> {
    let enabled: Vec<&IndexerState> = input.indexers.iter().filter(|i| i.enabled()).collect();
    let since = input.now - Duration::hours(6);
    let failing: Vec<String> = enabled
        .iter()
        .filter(|i| i.blocked(input.now) && i.initial_failure.is_some_and(|first| first > since))
        .map(|i| i.named_with_reason())
        .collect();
    if failing.is_empty() {
        return None;
    }
    Some(if failing.len() == enabled.len() {
        HealthIssue::new(
            "IndexerStatusCheck",
            IssueKind::Error,
            "indexerStatusAllUnavailable",
            format!(
                "All indexers are unavailable due to failures: {}",
                failing.join(", ")
            ),
            "#indexers-are-unavailable-due-to-failures",
        )
    } else {
        HealthIssue::new(
            "IndexerStatusCheck",
            IssueKind::Warning,
            "indexerStatusUnavailable",
            format!(
                "Indexers unavailable due to failures: {}",
                failing.join(", ")
            ),
            "#indexers-are-unavailable-due-to-failures",
        )
    })
}

/// Upstream's `ProxyCheck`, over what [`proxy_probe`] finds. Its bad
/// request error (the test request answered 400) needs that request,
/// which the probe doesn't make.
fn proxy_check(input: &HealthInput) -> Option<HealthIssue> {
    input.proxy_problem.as_ref().map(|problem| match problem {
        ProxyProblem::Unresolved { host } => HealthIssue::new(
            "ProxyCheck",
            IssueKind::Error,
            "proxyResolveIp",
            format!("Failed to resolve the IP Address for the Configured Proxy Host {host}"),
            "#proxy-failed-resolve-ip",
        ),
        ProxyProblem::Unreachable { address } => HealthIssue::new(
            "ProxyCheck",
            IssueKind::Error,
            "proxyFailed",
            format!("Failed to test proxy: {address}"),
            "#proxy-failed-test",
        ),
    })
}

/// Upstream's `RecyclingBinCheck`: only a bin that is set is checked.
/// Denkeeper has one bin for every library, so each report says so. A bin
/// that can't be read (D212) is a warning of our own: nothing is deleted
/// until the settings are saved again.
fn recycling_bin_check(input: &HealthInput) -> Option<HealthIssue> {
    if crate::media_settings::is_unreadable_bin(&input.recycle_bin) {
        return Some(HealthIssue::new(
            "RecyclingBinCheck",
            IssueKind::Warning,
            // v5's reasons are an enum: the nearest of upstream's.
            "recycleBinUnableToWrite",
            "The recycle bin setting can't be read: nothing is deleted or recycled until the media management settings are saved again".to_owned(),
            "#cannot-write-recycle-bin",
        ));
    }
    (!input.recycle_bin.trim().is_empty() && input.recycle_bin_unwritable).then(|| {
        HealthIssue::new(
            "RecyclingBinCheck",
            IssueKind::Error,
            "recycleBinUnableToWrite",
            format!(
                "Unable to write to configured recycling bin folder: {}. Ensure this path exists and is writable by the user running {APP_NAME}",
                input.recycle_bin
            ),
            "#cannot-write-recycle-bin",
        )
    })
}

fn root_folder_check(input: &HealthInput) -> Option<HealthIssue> {
    let missing: Vec<&str> = input
        .root_folders
        .iter()
        .filter(|f| !f.exists)
        .map(|f| f.path.as_str())
        .collect();
    match missing[..] {
        [] => {}
        [one] => {
            return Some(HealthIssue::new(
                "RootFolderCheck",
                IssueKind::Error,
                "rootFolderMissing",
                format!("Missing root folder: {one}"),
                "#missing-root-folder",
            ));
        }
        _ => {
            return Some(HealthIssue::new(
                "RootFolderCheck",
                IssueKind::Error,
                "rootFolderMultipleMissing",
                format!("Multiple root folders are missing: {}", missing.join(" | ")),
                "#missing-root-folder",
            ));
        }
    }
    if input.library != Library::Series {
        return None;
    }
    let empty: Vec<&str> = input
        .root_folders
        .iter()
        .filter(|f| f.empty)
        .map(|f| f.path.as_str())
        .collect();
    match empty[..] {
        [] => None,
        [one] => Some(HealthIssue::new(
            "RootFolderCheck",
            IssueKind::Warning,
            "rootFolderEmpty",
            format!("Empty root folder: {one}"),
            "#empty-root-folder",
        )),
        _ => Some(HealthIssue::new(
            "RootFolderCheck",
            IssueKind::Warning,
            "rootFolderEmpty",
            format!("Multiple root folders are empty: {}", empty.join(" | ")),
            "#empty-root-folder",
        )),
    }
}

/// Radarr's `MovieCollectionRootFolderCheck`.
fn collection_root_folder_check(input: &HealthInput) -> Option<HealthIssue> {
    let format = |(root, titles): &(String, Vec<String>)| format!("{root} ({})", titles.join(", "));
    match &input.missing_collection_roots[..] {
        [] => None,
        [one] => Some(HealthIssue::new(
            "MovieCollectionRootFolderCheck",
            IssueKind::Error,
            "rootFolderMissing",
            format!("Missing root folder for movie collection: {}", format(one)),
            "#movie-collection-missing-root-folder",
        )),
        many => Some(HealthIssue::new(
            "MovieCollectionRootFolderCheck",
            IssueKind::Error,
            "rootFolderMultipleMissing",
            format!(
                "Multiple root folders are missing for movie collections: {}",
                many.iter().map(format).collect::<Vec<_>>().join(" | ")
            ),
            "#movie-collection-missing-root-folder",
        )),
    }
}

/// Radarr's `RemovedMovieCheck`.
fn removed_movie_check(input: &HealthInput) -> Option<HealthIssue> {
    let text = input.removed_movies.join(", ");
    match input.removed_movies.len() {
        0 => None,
        1 => Some(HealthIssue::new(
            "RemovedMovieCheck",
            IssueKind::Error,
            "removedMovieSingle",
            format!("Movie {text} was removed from TMDb"),
            "#movie-was-removed-from-tmdb",
        )),
        _ => Some(HealthIssue::new(
            "RemovedMovieCheck",
            IssueKind::Error,
            "removedMovieMultiple",
            format!("Movies {text} were removed from TMDb"),
            "#movie-was-removed-from-tmdb",
        )),
    }
}

/// Lidarr's `RemovedArtistCheck`.
fn removed_artist_check(input: &HealthInput) -> Option<HealthIssue> {
    let text = input.removed_artists.join(", ");
    match input.removed_artists.len() {
        0 => None,
        1 => Some(HealthIssue::new(
            "RemovedArtistCheck",
            IssueKind::Error,
            "removedArtistSingle",
            format!("Artist {text} was removed from MusicBrainz"),
            "#artist-removed-from-musicbrainz",
        )),
        _ => Some(HealthIssue::new(
            "RemovedArtistCheck",
            IssueKind::Error,
            "removedArtistMultiple",
            format!("Artists {text} were removed from MusicBrainz"),
            "#artist-removed-from-musicbrainz",
        )),
    }
}

/// Clients that answered their last poll, with their folders.
fn working_clients(input: &HealthInput) -> impl Iterator<Item = (&ClientState, &FolderState)> {
    input.clients.iter().filter_map(|client| {
        (client.enabled && client.poll_error.is_none())
            .then_some(client.folders.as_ref())
            .flatten()
            .map(|folders| (client, folders))
    })
}

/// `a` and `b` are the same folder or one holds the other.
fn overlapping(a: &str, b: &str) -> bool {
    let (a, b) = (disk::clean_path(a), disk::clean_path(b));
    a == b || disk::is_parent_path(&a, &b) || disk::is_parent_path(&b, &a)
}

/// Upstream's `DownloadClientRootFolderCheck`: downloads land in a root
/// folder (or a folder inside one).
fn download_client_root_folder_check(input: &HealthInput) -> Option<HealthIssue> {
    working_clients(input).find_map(|(client, folders)| {
        let completed = disk::clean_path(folders.completed.as_deref()?);
        let root = input
            .stored_root_folders
            .iter()
            .find(|root| **root == completed || disk::is_parent_path(root, &completed))?;
        Some(HealthIssue::new(
            "DownloadClientRootFolderCheck",
            IssueKind::Warning,
            "downloadClientRootFolder",
            format!(
                "Download client {} places downloads in the root folder {root}. You should not download to a root folder.",
                client.name
            ),
            "#downloads-in-root-folder",
        ))
    })
}

// D15's folder checks. v5 has no reasons of their own, so they use the
// closest, `downloadClientRootFolder` (D36), and say the rest in the message.

/// The client's Denkeeper folder also holds other categories' downloads:
/// the cleanup list can't tell them apart.
fn download_folder_shared_check(input: &HealthInput) -> Option<HealthIssue> {
    working_clients(input).find_map(|(client, folders)| {
        let completed = folders.completed.as_deref()?;
        let first = folders.foreign.first()?;
        let more = folders.foreign.len() - 1;
        Some(HealthIssue::new(
            "DownloadClientFolderSharedCheck",
            IssueKind::Warning,
            "downloadClientRootFolder",
            format!(
                "Download client {}'s folder {completed} also holds other downloads ({first}{}). Give {APP_NAME} a folder of its own so Activity > Cleanup only lists its own downloads.",
                client.name,
                if more > 0 { format!(" and {more} more") } else { String::new() }
            ),
            "#downloads-in-root-folder",
        ))
    })
}

/// Unfinished downloads sit in (or around) the finished folder, so partial
/// files mix with finished ones.
fn incomplete_folder_check(input: &HealthInput) -> Option<HealthIssue> {
    working_clients(input).find_map(|(client, folders)| {
        let completed = folders.completed.as_deref()?;
        let incomplete = folders.incomplete.as_deref()?;
        overlapping(completed, incomplete).then(|| {
            HealthIssue::new(
                "DownloadClientIncompleteFolderCheck",
                IssueKind::Warning,
                "downloadClientRootFolder",
                format!(
                    "Download client {} keeps unfinished downloads in {incomplete}, which overlaps its finished folder {completed}. Use separate folders.",
                    client.name
                ),
                "#downloads-in-root-folder",
            )
        })
    })
}

/// The download folder and a library folder are on different filesystems:
/// imports can't be hardlinked, so seeding torrents are copied and take
/// twice the space.
fn download_filesystem_check(input: &HealthInput) -> Option<HealthIssue> {
    working_clients(input).find_map(|(client, folders)| {
        let completed = folders.completed.as_deref()?;
        let device = folders.completed_device?;
        let apart: Vec<&str> = input
            .root_folders
            .iter()
            .filter(|root| root.device.is_some_and(|other| other != device))
            .map(|root| root.path.as_str())
            .collect();
        (!apart.is_empty()).then(|| {
            HealthIssue::new(
                "DownloadClientFilesystemCheck",
                IssueKind::Warning,
                "downloadClientRootFolder",
                format!(
                    "Download client {}'s folder {completed} is on a different filesystem from {}: imports are copied instead of hardlinked, so seeding downloads take twice the space.",
                    client.name,
                    apart.join(" | ")
                ),
                "#downloads-in-root-folder",
            )
        })
    })
}

/// The root folder each series path sits in: the deepest stored root
/// folder holding it, else the path's parent (upstream's
/// `GetBestRootFolderPath`). Distinct, in first-seen order.
#[must_use]
pub fn series_root_folders(roots: &[String], series_paths: &[String]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for path in series_paths {
        let best = roots
            .iter()
            .filter(|root| disk::is_parent_path(root, path))
            .max_by_key(|root| root.len())
            .cloned()
            .or_else(|| {
                std::path::Path::new(path)
                    .parent()
                    .map(|parent| parent.to_string_lossy().into_owned())
            });
        if let Some(best) = best
            && !found.contains(&best)
        {
            found.push(best);
        }
    }
    found
}

/// Denkeeper's own: `backup.database_dump` is on but the dump can't be
/// made. Backups still run, without it. API v5 has no reason for this, so
/// the generic `serverNotification` is used.
/// Denkeeper's own (D191): a paused queue stops every library's work,
/// so each report says so until it is resumed.
fn tasks_paused_check(input: &HealthInput) -> Option<HealthIssue> {
    input.tasks_paused.then(|| {
        HealthIssue::new(
            "TasksPausedCheck",
            IssueKind::Warning,
            "serverNotification",
            "Tasks are paused: no command, scheduled or manual, starts until they are resumed on System > Tasks".to_owned(),
            "",
        )
    })
}

/// The source of [`waiting_for_removal_check`]'s issue: System > Status
/// links it to the queue.
pub const WAITING_FOR_REMOVAL_SOURCE: &str = "DownloadsWaitingForRemovalCheck";

/// Denkeeper's own: downloads not imported because no file was an
/// upgrade wait for the user on Activity > Queue, never removed on their
/// own; after a week the report names them, so they aren't forgotten
/// in the client.
fn waiting_for_removal_check(input: &HealthInput) -> Option<HealthIssue> {
    (!input.waiting_for_removal.is_empty()).then(|| {
        HealthIssue::new(
            WAITING_FOR_REMOVAL_SOURCE,
            IssueKind::Warning,
            "serverNotification",
            format!(
                "Downloads not imported as no file was an upgrade have waited for removal for more than {} days: {}. Import or remove them on Activity > Queue",
                crate::downloads::awaiting_removal::WAITING_TOO_LONG.num_days(),
                input.waiting_for_removal.join(", ")
            ),
            "",
        )
    })
}

fn backup_dump_check(input: &HealthInput) -> Option<HealthIssue> {
    input.backup_dump_problem.as_ref().map(|problem| {
        HealthIssue::new(
            "BackupDatabaseDumpCheck",
            IssueKind::Warning,
            "serverNotification",
            format!("Backups are made without the database dump: {problem}"),
            "#backups",
        )
    })
}

/// Denkeeper's own: a restore was asked for, but its database dump
/// couldn't be loaded at this start; the database is unchanged.
fn backup_restore_check(input: &HealthInput) -> Option<HealthIssue> {
    input.backup_restore_problem.as_ref().map(|problem| {
        HealthIssue::new(
            "BackupRestoreCheck",
            IssueKind::Error,
            "serverNotification",
            format!("Restoring the database from the backup failed, the database is unchanged: {problem}"),
            "#backups",
        )
    })
}

/// Loads [`HealthInput`] and runs the checks.
/// The failing checks of `library`'s report.
pub async fn health_report(
    pool: &PgPool,
    api_key_length: usize,
    library: Library,
) -> Result<Vec<HealthIssue>, denkeeper_db::sqlx::Error> {
    let paths_of = |roots: Vec<denkeeper_db::library::RootFolder>| {
        roots.into_iter().map(|root| root.path).collect::<Vec<_>>()
    };
    let (roots, paths) = match library {
        Library::Series => (
            paths_of(denkeeper_db::library::root_folders(pool).await?),
            denkeeper_db::library::series_paths(pool).await?,
        ),
        Library::Movies => (
            paths_of(denkeeper_db::library::movie_root_folders(pool).await?),
            denkeeper_db::library::movie_paths(pool).await?,
        ),
        Library::Music => (
            denkeeper_db::music::music_root_folders(pool)
                .await?
                .into_iter()
                .map(|root| root.path)
                .collect(),
            denkeeper_db::music::artist_paths(pool).await?,
        ),
    };
    let folders = series_root_folders(&roots, &paths);
    let (removed_movies, collections) = if library == Library::Movies {
        // The deleted ones only, not every movie's whole row (D181).
        let removed = denkeeper_db::movies::removed_movies(pool)
            .await?
            .into_iter()
            .map(|(title, tmdb_id)| format!("{title} (tmdbid {tmdb_id})"))
            .collect();
        let collections: Vec<(String, String)> =
            denkeeper_db::movies::movie_collections(pool, None)
                .await?
                .into_iter()
                .map(|collection| (collection.root_folder_path, collection.title))
                .collect();
        (removed, collections)
    } else {
        (Vec::new(), Vec::new())
    };
    let removed_artists = if library == Library::Music {
        denkeeper_db::music::removed_artists(pool)
            .await?
            .into_iter()
            .map(|(name, mbid)| format!("{name} (mbid {mbid})"))
            .collect()
    } else {
        Vec::new()
    };
    let stored = denkeeper_db::downloads::client_folders(pool).await?;
    let mut clients: Vec<ClientState> = denkeeper_db::downloads::download_clients(pool, library)
        .await?
        .into_iter()
        .map(|client| ClientState {
            folders: stored
                .iter()
                .find(|(id, _)| *id == client.id)
                .and_then(|(_, folders)| folders.as_ref())
                .map(stored_folders),
            name: client.definition.name,
            enabled: client.definition.enable,
            poll_error: client.poll_error,
        })
        .collect();
    let known_roots = roots.clone();
    let recycle_bin = crate::media_settings::media_management(pool)
        .await?
        .recycle_bin;
    // A bin that can't be read names no folder to probe.
    let bin = if crate::media_settings::is_unreadable_bin(&recycle_bin) {
        String::new()
    } else {
        recycle_bin.trim().to_owned()
    };
    let (root_folders, clients, missing_collection_roots, recycle_bin_unwritable) =
        tokio::task::spawn_blocking(move || {
            let root_folders = folders
                .into_iter()
                .map(|path| {
                    let entries = std::fs::read_dir(&path);
                    RootFolderState {
                        exists: std::path::Path::new(&path).is_dir(),
                        empty: entries.is_ok_and(|mut entries| entries.next().is_none()),
                        device: device(&path),
                        path,
                    }
                })
                .collect();
            for client in &mut clients {
                if let Some(folders) = &mut client.folders {
                    folders.completed_device = folders.completed.as_deref().and_then(device);
                }
            }
            (
                root_folders,
                clients,
                missing_collection_roots(&known_roots, collections),
                !bin.is_empty() && !disk::folder_writable(&bin),
            )
        })
        .await
        .unwrap_or_default();
    let statuses = denkeeper_db::indexers::indexer_statuses(pool).await?;
    let indexers = denkeeper_db::indexers::indexers(pool, library)
        .await?
        .into_iter()
        .map(|indexer| {
            let status = statuses.iter().find(|s| s.indexer_id == indexer.id);
            IndexerState {
                name: indexer.definition.name,
                rss: indexer.definition.enable_rss,
                automatic_search: indexer.definition.enable_automatic_search,
                interactive_search: indexer.definition.enable_interactive_search,
                disabled_till: status.and_then(|s| s.disabled_till),
                initial_failure: status.and_then(|s| s.initial_failure),
                last_failure: status.and_then(|s| s.last_failure.clone()),
            }
        })
        .collect();
    let client_settings = denkeeper_db::client_settings::download_client_settings(pool).await?;
    let proxy_problem = match crate::outbound_proxy::stored(pool).await? {
        Some(proxy) => proxy_probe::proxy_problem(&proxy).await,
        None => None,
    };
    let now = Utc::now();
    let waiting_since = now - crate::downloads::awaiting_removal::WAITING_TOO_LONG;
    let waiting_for_removal = denkeeper_db::downloads::awaiting_removals(pool)
        .await?
        .into_iter()
        .filter(|waiting| waiting.library == library && waiting.since < waiting_since)
        .map(|waiting| waiting.title)
        .collect();
    let mut issues = run_checks(&HealthInput {
        library,
        now,
        api_key_length,
        root_folders,
        stored_root_folders: roots,
        clients,
        indexers,
        backup_dump_problem: crate::backup::dump_problem().await,
        backup_restore_problem: crate::backup_restore::restore_problem(),
        removed_movies,
        removed_artists,
        missing_collection_roots,
        tasks_paused: denkeeper_db::commands::paused(pool).await?,
        recycle_bin,
        recycle_bin_unwritable,
        completed_download_handling: client_settings.enable_completed_download_handling,
        proxy_problem,
        waiting_for_removal,
    });
    let wiki_app = match library {
        Library::Series => "sonarr",
        Library::Movies => "radarr",
        Library::Music => "lidarr",
    };
    for issue in &mut issues {
        issue.wiki_app = wiki_app;
    }
    Ok(issues)
}

/// `library`'s name in [`denkeeper_db::health_dismissals`].
#[must_use]
pub fn library_key(library: Library) -> &'static str {
    match library {
        Library::Series => "series",
        Library::Movies => "movies",
        Library::Music => "music",
    }
}

/// [`health_report`] without the issues the user dismissed or snoozed
/// (D190): what the APIs and pages show.
pub async fn visible_health(
    pool: &PgPool,
    api_key_length: usize,
    library: Library,
) -> Result<Vec<HealthIssue>, denkeeper_db::sqlx::Error> {
    let issues = health_report(pool, api_key_length, library).await?;
    let dismissed = denkeeper_db::health_dismissals::health_dismissals(pool).await?;
    Ok(issues
        .into_iter()
        .filter(|issue| !is_dismissed(&dismissed, library, issue))
        .collect())
}

/// What a dismissal of an issue is kept by and matched on (D192): its
/// message, without the indexer status check's failure reasons, which
/// change while the issue lasts (D191), so dismissing "Indexers
/// unavailable due to failures: Jackett (HTTP 503)" holds while Jackett
/// keeps failing for other reasons. Applied to both sides, so an indexer
/// whose name has parentheses only matches more broadly.
#[must_use]
pub fn dismissal_message(source: &str, message: &str) -> String {
    if source != "IndexerStatusCheck" {
        return message.to_owned();
    }
    let mut kept = String::with_capacity(message.len());
    let mut depth = 0_usize;
    for c in message.chars() {
        match c {
            '(' => {
                if depth == 0 {
                    kept.truncate(kept.trim_end().len());
                }
                depth += 1;
            }
            ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => kept.push(c),
            _ => {}
        }
    }
    kept
}

/// `issue` of `library`'s report is one the user dismissed or snoozed:
/// a dismissal of the same library and check with the same
/// [`dismissal_message`].
#[must_use]
pub fn is_dismissed(
    dismissals: &[denkeeper_db::health_dismissals::HealthDismissal],
    library: Library,
    issue: &HealthIssue,
) -> bool {
    let key = library_key(library);
    let message = dismissal_message(issue.source, &issue.message);
    dismissals.iter().any(|dismissal| {
        dismissal.library == key
            && dismissal.source == issue.source
            && dismissal_message(&dismissal.source, &dismissal.message) == message
    })
}

/// Two libraries' issues as one list, for the announcements (which are
/// kept per source): a source failing in both is one issue, its messages
/// joined by ` | ` when they differ, an error if either is.
#[must_use]
pub fn merged(shows: Vec<HealthIssue>, movies: Vec<HealthIssue>) -> Vec<HealthIssue> {
    let mut issues = shows;
    for movie in movies {
        match issues.iter_mut().find(|issue| issue.source == movie.source) {
            Some(issue) => {
                if issue.message != movie.message {
                    issue.message = format!("{} | {}", issue.message, movie.message);
                }
                if movie.kind == IssueKind::Error {
                    issue.kind = IssueKind::Error;
                }
            }
            None => issues.push(movie),
        }
    }
    issues
}

/// Radarr's collection root folder rule: empty, invalid, not one of the
/// movies' root folders, or not on disk. Blocking (reads the disk).
fn missing_collection_roots(
    roots: &[String],
    collections: Vec<(String, String)>,
) -> Vec<(String, Vec<String>)> {
    let mut missing: Vec<(String, Vec<String>)> = Vec::new();
    for (root, title) in collections {
        if let Some((_, titles)) = missing.iter_mut().find(|(path, _)| *path == root) {
            titles.push(title);
            continue;
        }
        let known = roots
            .iter()
            .any(|known| disk::clean_path(known) == disk::clean_path(&root));
        if root.trim().is_empty()
            || !disk::is_valid_path(&root)
            || !known
            || !std::path::Path::new(&root).is_dir()
        {
            missing.push((root, vec![title]));
        }
    }
    missing
}

/// The poll's stored `{"completed", "incomplete", "foreign"}`.
fn stored_folders(value: &serde_json::Value) -> FolderState {
    let text = |key: &str| value[key].as_str().map(str::to_owned);
    FolderState {
        completed: text("completed"),
        incomplete: text("incomplete"),
        foreign: value["foreign"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        completed_device: None,
    }
}

/// The filesystem `path` is on; `None` where it can't be read (or off Unix).
#[cfg(unix)]
fn device(path: &str) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|meta| meta.dev())
}

#[cfg(not(unix))]
fn device(_path: &str) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexer(name: &str) -> IndexerState {
        IndexerState {
            name: name.to_owned(),
            rss: true,
            automatic_search: true,
            interactive_search: true,
            disabled_till: None,
            initial_failure: None,
            last_failure: None,
        }
    }

    fn healthy() -> HealthInput {
        HealthInput {
            library: Library::Series,
            now: Utc::now(),
            api_key_length: 32,
            root_folders: vec![RootFolderState {
                path: "/tv".to_owned(),
                exists: true,
                empty: false,
                device: Some(1),
            }],
            stored_root_folders: vec!["/tv".to_owned()],
            clients: vec![ClientState {
                name: "Transmission".to_owned(),
                enabled: true,
                poll_error: None,
                folders: Some(FolderState {
                    completed: Some("/downloads/tv".to_owned()),
                    incomplete: Some("/downloads/incomplete".to_owned()),
                    foreign: Vec::new(),
                    completed_device: Some(1),
                }),
            }],
            indexers: vec![indexer("Jackett"), indexer("Nyaa")],
            backup_dump_problem: None,
            backup_restore_problem: None,
            removed_movies: Vec::new(),
            removed_artists: Vec::new(),
            missing_collection_roots: Vec::new(),
            tasks_paused: false,
            recycle_bin: String::new(),
            recycle_bin_unwritable: false,
            completed_download_handling: true,
            proxy_problem: None,
            waiting_for_removal: Vec::new(),
        }
    }

    fn reasons(input: &HealthInput) -> Vec<&'static str> {
        run_checks(input).iter().map(|issue| issue.reason).collect()
    }

    #[test]
    fn a_healthy_setup_has_no_issues() {
        assert!(
            run_checks(&healthy()).is_empty(),
            "a healthy setup reports no issues: {:?}",
            reasons(&healthy())
        );
    }

    #[test]
    fn a_database_dump_that_cant_be_made_warns() {
        let mut input = healthy();
        input.backup_dump_problem = Some("pg_dump can't run: No such file or directory".to_owned());
        let issues = run_checks(&input);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].source, "BackupDatabaseDumpCheck");
        assert_eq!(issues[0].kind, IssueKind::Warning);
        assert_eq!(
            issues[0].message,
            "Backups are made without the database dump: pg_dump can't run: No such file or directory"
        );
    }

    #[test]
    fn a_failed_restore_is_an_error() {
        let mut input = healthy();
        input.backup_restore_problem = Some("psql failed (exit status: 3)".to_owned());
        let issues = run_checks(&input);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].source, "BackupRestoreCheck");
        assert_eq!(issues[0].kind, IssueKind::Error);
        assert_eq!(
            issues[0].message,
            "Restoring the database from the backup failed, the database is unchanged: psql failed (exit status: 3)"
        );
    }

    #[test]
    fn downloads_waiting_for_removal_too_long_are_named() {
        let mut input = healthy();
        assert!(run_checks(&input).is_empty(), "none waiting");
        input.waiting_for_removal = vec![
            "Show.S01E01.720p.HDTV-GRP".to_owned(),
            "Show.S01E02.720p.HDTV-GRP".to_owned(),
        ];
        let issues = run_checks(&input);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].source, WAITING_FOR_REMOVAL_SOURCE);
        assert_eq!(issues[0].kind, IssueKind::Warning);
        assert_eq!(
            issues[0].message,
            "Downloads not imported as no file was an upgrade have waited for removal for more than 7 days: Show.S01E01.720p.HDTV-GRP, Show.S01E02.720p.HDTV-GRP. Import or remove them on Activity > Queue"
        );
    }

    #[test]
    fn paused_tasks_are_a_warning_in_every_library() {
        for library in [Library::Series, Library::Movies, Library::Music] {
            let mut input = healthy();
            input.library = library;
            input.tasks_paused = true;
            let sources: Vec<&str> = run_checks(&input)
                .iter()
                .map(|issue| issue.source)
                .collect();
            assert!(
                sources.contains(&"TasksPausedCheck"),
                "{library:?}: {sources:?}"
            );
        }
    }

    #[test]
    fn an_unwritable_recycle_bin_is_an_error_in_every_library() {
        for library in [Library::Series, Library::Movies, Library::Music] {
            let mut input = healthy();
            input.library = library;
            input.recycle_bin = "/recycle".to_owned();
            assert!(
                run_checks(&input).is_empty(),
                "{library:?}: a writable bin is fine"
            );
            input.recycle_bin_unwritable = true;
            let issues = run_checks(&input);
            assert_eq!(issues.len(), 1, "{library:?}: {issues:?}");
            assert_eq!(issues[0].source, "RecyclingBinCheck", "{library:?}");
            assert_eq!(issues[0].kind, IssueKind::Error, "{library:?}");
            assert_eq!(issues[0].reason, "recycleBinUnableToWrite", "{library:?}");
            assert_eq!(
                issues[0].message,
                "Unable to write to configured recycling bin folder: /recycle. Ensure this path exists and is writable by the user running Denkeeper",
                "{library:?}: upstream's message"
            );
            assert_eq!(
                issues[0].resource().wiki_url,
                "https://wiki.servarr.com/sonarr/system#cannot-write-recycle-bin",
                "{library:?}: upstream's wiki link"
            );
        }
        let mut input = healthy();
        input.recycle_bin = "  ".to_owned();
        input.recycle_bin_unwritable = true;
        assert!(
            run_checks(&input).is_empty(),
            "no bin set: nothing to check, as upstream"
        );
    }

    #[test]
    fn an_unreadable_recycle_bin_is_a_warning_without_its_placeholder() {
        let mut input = healthy();
        input.recycle_bin = crate::media_settings::UNREADABLE_BIN.to_owned();
        input.recycle_bin_unwritable = true;
        let issues = run_checks(&input);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].source, "RecyclingBinCheck");
        assert_eq!(issues[0].kind, IssueKind::Warning);
        assert_eq!(
            issues[0].reason, "recycleBinUnableToWrite",
            "upstream's reasons only"
        );
        assert!(
            !issues[0].message.contains('\0') && issues[0].message.contains("can't be read"),
            "says what is wrong, not the placeholder: {:?}",
            issues[0].message
        );
    }

    #[test]
    fn completed_download_handling_off_warns_in_every_library() {
        for library in [Library::Series, Library::Movies, Library::Music] {
            let mut input = healthy();
            input.library = library;
            input.completed_download_handling = false;
            let issues = run_checks(&input);
            assert_eq!(issues.len(), 1, "{library:?}: {issues:?}");
            assert_eq!(issues[0].source, "ImportMechanismCheck", "{library:?}");
            assert_eq!(issues[0].kind, IssueKind::Warning, "{library:?}");
            assert_eq!(
                issues[0].reason, "importMechanismHandlingDisabled",
                "{library:?}"
            );
            assert_eq!(
                issues[0].message, "Enable Completed Download Handling",
                "{library:?}: upstream's message"
            );
            assert_eq!(
                issues[0].resource().wiki_url,
                "https://wiki.servarr.com/sonarr/system#completed-download-handling-is-disabled",
                "{library:?}: upstream's wiki link"
            );
        }
    }

    #[test]
    fn a_proxy_that_cant_be_used_is_an_error() {
        let mut input = healthy();
        input.proxy_problem = Some(ProxyProblem::Unresolved {
            host: "proxy.lan".to_owned(),
        });
        let issues = run_checks(&input);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(
            (issues[0].source, issues[0].kind, issues[0].reason),
            ("ProxyCheck", IssueKind::Error, "proxyResolveIp"),
            "upstream's error"
        );
        assert_eq!(
            issues[0].message,
            "Failed to resolve the IP Address for the Configured Proxy Host proxy.lan",
            "upstream's message"
        );
        assert_eq!(
            issues[0].resource().wiki_url,
            "https://wiki.servarr.com/sonarr/system#proxy-failed-resolve-ip",
            "upstream's wiki link"
        );
        input.proxy_problem = Some(ProxyProblem::Unreachable {
            address: "http://proxy.lan:3128".to_owned(),
        });
        let issues = run_checks(&input);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].reason, "proxyFailed", "{issues:?}");
        assert_eq!(
            issues[0].message, "Failed to test proxy: http://proxy.lan:3128",
            "upstream's message"
        );
        assert_eq!(
            issues[0].resource().wiki_url,
            "https://wiki.servarr.com/sonarr/system#proxy-failed-test",
            "upstream's wiki link"
        );
    }

    #[test]
    fn download_clients_none_or_failing() {
        let mut input = healthy();
        input.clients[0].poll_error = Some("Connection refused".to_owned());
        let issues = run_checks(&input);
        assert_eq!(issues[0].reason, "downloadClientCheckUnableToCommunicate");
        assert_eq!(
            issues[0].message,
            "Unable to communicate with Transmission. Connection refused"
        );
        assert_eq!(issues[0].kind, IssueKind::Error);
        input.clients[0].enabled = false;
        assert_eq!(reasons(&input), ["downloadClientCheckNoneAvailable"]);
    }

    #[test]
    fn indexers_none_enabled_or_all_backed_off() {
        let mut input = healthy();
        let now = input.now;
        for indexer in &mut input.indexers {
            indexer.disabled_till = Some(now + Duration::minutes(5));
            indexer.initial_failure = Some(now - Duration::minutes(30));
        }
        assert_eq!(
            reasons(&input),
            [
                "indexerRssNoIndexersAvailable",
                "indexerSearchNoAvailableIndexers",
                "indexerStatusAllUnavailable"
            ]
        );
        // One of two, failing for longer than six hours: not this check's.
        input.indexers[1].disabled_till = None;
        input.indexers[0].initial_failure = Some(now - Duration::hours(7));
        assert!(
            reasons(&input).is_empty(),
            "an indexer failing for over six hours is another check's: {:?}",
            reasons(&input)
        );
        input.indexers[0].initial_failure = Some(now - Duration::hours(1));
        let issues = run_checks(&input);
        assert_eq!(
            issues[0].message,
            "Indexers unavailable due to failures: Jackett"
        );
        // Why, when the failure was recorded (D191).
        input.indexers[0].last_failure = Some("HTTP 503: Service Unavailable".to_owned());
        assert_eq!(
            run_checks(&input)[0].message,
            "Indexers unavailable due to failures: Jackett (HTTP 503: Service Unavailable)"
        );
        input.indexers[1].disabled_till = Some(now + Duration::minutes(5));
        input.indexers[1].initial_failure = Some(now - Duration::minutes(5));
        let all = run_checks(&input);
        let status = all
            .iter()
            .find(|issue| issue.source == "IndexerStatusCheck")
            .unwrap();
        assert!(
            status
                .message
                .starts_with("All indexers are unavailable due to failures: Jackett (HTTP 503"),
            "{}",
            status.message
        );

        let mut input = healthy();
        for indexer in &mut input.indexers {
            indexer.rss = false;
            indexer.interactive_search = false;
        }
        assert_eq!(
            reasons(&input),
            ["indexerRssNoIndexersEnabled", "indexerSearchNoInteractive"]
        );
    }

    #[test]
    fn dismissals_hold_while_only_the_reasons_change() {
        let now = Utc::now();
        let mut input = healthy();
        input.indexers[0].disabled_till = Some(now + Duration::minutes(5));
        input.indexers[0].initial_failure = Some(now - Duration::hours(1));
        input.indexers[0].last_failure = Some("HTTP 503: down (try later)".to_owned());
        let issue = run_checks(&input)
            .into_iter()
            .find(|issue| issue.source == "IndexerStatusCheck")
            .unwrap();
        assert_eq!(
            issue.message,
            "Indexers unavailable due to failures: Jackett (HTTP 503: down [try later])",
            "the reason's parentheses become brackets"
        );
        assert_eq!(
            dismissal_message(issue.source, &issue.message),
            "Indexers unavailable due to failures: Jackett"
        );
        assert_eq!(
            dismissal_message("RootFolderCheck", "Missing root folder: /tv (old)"),
            "Missing root folder: /tv (old)",
            "other checks keep their message"
        );
        let dismissal = denkeeper_db::health_dismissals::HealthDismissal {
            id: 1,
            library: "series".to_owned(),
            source: "IndexerStatusCheck".to_owned(),
            message: "Indexers unavailable due to failures: Jackett (The request timed out)"
                .to_owned(),
            until: None,
        };
        let dismissals = [dismissal];
        assert!(
            is_dismissed(&dismissals, Library::Series, &issue),
            "another reason, the same issue (D192)"
        );
        assert!(
            !is_dismissed(&dismissals, Library::Movies, &issue),
            "another library's"
        );
        input.indexers[1].disabled_till = Some(now + Duration::minutes(5));
        input.indexers[1].initial_failure = Some(now - Duration::minutes(5));
        let both = run_checks(&input)
            .into_iter()
            .find(|issue| issue.source == "IndexerStatusCheck")
            .unwrap();
        assert!(
            !is_dismissed(&dismissals, Library::Series, &both),
            "another indexer failing is a new issue"
        );
    }

    #[test]
    fn root_folders_missing_before_empty() {
        let mut input = healthy();
        input.root_folders.push(RootFolderState {
            path: "/anime".to_owned(),
            exists: true,
            empty: true,
            device: Some(1),
        });
        assert_eq!(run_checks(&input)[0].message, "Empty root folder: /anime");
        input.root_folders[0].exists = false;
        let issue = &run_checks(&input)[0];
        assert_eq!(issue.message, "Missing root folder: /tv");
        assert_eq!(issue.kind, IssueKind::Error);
        assert_eq!(
            issue.resource().wiki_url,
            "https://wiki.servarr.com/sonarr/system#missing-root-folder"
        );
        input.root_folders[1].exists = false;
        assert_eq!(
            run_checks(&input)[0].message,
            "Multiple root folders are missing: /tv | /anime"
        );
    }

    #[test]
    fn download_folders_inside_the_library_shared_overlapping_or_apart() {
        fn folders(input: &mut HealthInput) -> &mut FolderState {
            input.clients[0].folders.as_mut().unwrap()
        }
        let mut input = healthy();
        folders(&mut input).completed = Some("/tv/downloads/".to_owned());
        let issues = run_checks(&input);
        assert_eq!(issues[0].source, "DownloadClientRootFolderCheck");
        assert_eq!(
            issues[0].message,
            "Download client Transmission places downloads in the root folder /tv. You should not download to a root folder."
        );

        let mut input = healthy();
        folders(&mut input).foreign = vec!["Movie.2024".to_owned(), "Other".to_owned()];
        let issues = run_checks(&input);
        assert_eq!(issues[0].source, "DownloadClientFolderSharedCheck");
        assert!(
            issues[0].message.contains("(Movie.2024 and 1 more)"),
            "{}",
            issues[0].message
        );

        let mut input = healthy();
        folders(&mut input).incomplete = Some("/downloads/tv/.incomplete".to_owned());
        assert_eq!(
            run_checks(&input)[0].source,
            "DownloadClientIncompleteFolderCheck"
        );

        let mut input = healthy();
        folders(&mut input).completed_device = Some(2);
        let issues = run_checks(&input);
        assert_eq!(issues[0].source, "DownloadClientFilesystemCheck");
        assert_eq!(issues[0].reason, "downloadClientRootFolder");

        // A client whose last poll failed gets DownloadClientCheck's error
        // only, not folder warnings from stale data.
        input.clients[0].poll_error = Some("refused".to_owned());
        let sources: Vec<_> = run_checks(&input).iter().map(|i| i.source).collect();
        assert_eq!(sources, ["DownloadClientCheck"]);
    }

    #[test]
    fn stored_folders_read_back() {
        let stored = serde_json::json!({"completed": "/d", "incomplete": null, "foreign": ["a"]});
        assert_eq!(
            stored_folders(&stored),
            FolderState {
                completed: Some("/d".to_owned()),
                incomplete: None,
                foreign: vec!["a".to_owned()],
                completed_device: None,
            }
        );
    }

    #[test]
    fn short_api_keys_are_flagged() {
        let mut input = healthy();
        input.api_key_length = 16;
        assert_eq!(reasons(&input), ["minimumApiKeyLength"]);
    }

    #[test]
    fn series_sit_in_their_deepest_root_folder_or_their_parent() {
        let roots = ["/mnt".to_owned(), "/mnt/TV".to_owned()];
        let paths = [
            "/mnt/TV/Andor".to_owned(),
            "/mnt/TV/Fargo".to_owned(),
            "/mnt/Other/Show".to_owned(),
            "/elsewhere/Show".to_owned(),
        ];
        assert_eq!(
            series_root_folders(&roots, &paths),
            ["/mnt/TV", "/mnt", "/elsewhere"]
        );
    }

    #[test]
    fn the_movies_report_has_radarrs_checks() {
        let mut input = healthy();
        input.library = Library::Movies;
        input.root_folders[0].empty = true;
        assert!(
            reasons(&input).is_empty(),
            "Radarr has no empty root folder check"
        );
        input.removed_movies = vec!["Gone (tmdbid 5)".to_owned()];
        input.missing_collection_roots =
            vec![("/old".to_owned(), vec!["A".to_owned(), "B".to_owned()])];
        let issues = run_checks(&input);
        assert_eq!(
            issues
                .iter()
                .map(|issue| issue.message.as_str())
                .collect::<Vec<_>>(),
            [
                "Missing root folder for movie collection: /old (A, B)",
                "Movie Gone (tmdbid 5) was removed from TMDb",
            ]
        );
        input.removed_movies.push("Lost (tmdbid 6)".to_owned());
        assert_eq!(
            run_checks(&input)[1].message,
            "Movies Gone (tmdbid 5), Lost (tmdbid 6) were removed from TMDb"
        );
    }

    #[test]
    fn the_music_report_has_lidarrs_checks() {
        let mut input = healthy();
        input.library = Library::Music;
        input.root_folders[0].empty = true;
        assert!(
            reasons(&input).is_empty(),
            "Lidarr has no empty root folder check"
        );
        input.removed_artists = vec!["Gone (mbid a)".to_owned()];
        assert_eq!(
            run_checks(&input)[0].message,
            "Artist Gone (mbid a) was removed from MusicBrainz"
        );
        input.removed_artists.push("Lost (mbid b)".to_owned());
        let issues = run_checks(&input);
        assert_eq!(issues[0].reason, "removedArtistMultiple");
        assert_eq!(
            issues[0].message,
            "Artists Gone (mbid a), Lost (mbid b) were removed from MusicBrainz"
        );
    }

    #[test]
    fn collection_roots_must_be_known_and_on_disk() {
        let here = std::env::temp_dir().display().to_string();
        let collections = vec![
            (here.clone(), "Fine".to_owned()),
            ("/nowhere/at/all".to_owned(), "Lost".to_owned()),
            (String::new(), "Blank".to_owned()),
            ("/nowhere/at/all".to_owned(), "Also".to_owned()),
        ];
        assert_eq!(
            missing_collection_roots(&[here, "/nowhere/at/all".to_owned()], collections),
            [
                (
                    "/nowhere/at/all".to_owned(),
                    vec!["Lost".to_owned(), "Also".to_owned()]
                ),
                (String::new(), vec!["Blank".to_owned()]),
            ]
        );
    }

    #[test]
    fn both_libraries_merge_by_source() {
        let issue = |source, kind, message: &str| {
            HealthIssue::new(source, kind, "x", message.to_owned(), "#x")
        };
        let merged = merged(
            vec![
                issue("ApiKeyValidationCheck", IssueKind::Error, "short"),
                issue(
                    "RootFolderCheck",
                    IssueKind::Warning,
                    "Empty root folder: /tv",
                ),
            ],
            vec![
                issue("ApiKeyValidationCheck", IssueKind::Error, "short"),
                issue(
                    "RootFolderCheck",
                    IssueKind::Error,
                    "Missing root folder: /movies",
                ),
                issue("RemovedMovieCheck", IssueKind::Error, "gone"),
            ],
        );
        assert_eq!(
            merged
                .iter()
                .map(|issue| (issue.source, issue.kind, issue.message.as_str()))
                .collect::<Vec<_>>(),
            [
                ("ApiKeyValidationCheck", IssueKind::Error, "short"),
                (
                    "RootFolderCheck",
                    IssueKind::Error,
                    "Empty root folder: /tv | Missing root folder: /movies"
                ),
                ("RemovedMovieCheck", IssueKind::Error, "gone"),
            ]
        );
    }
}
