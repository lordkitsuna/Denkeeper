//! The download folder cleanup list (D15): what in the client and its
//! folders no longer serves the library, each with a reason. Read-only:
//! nothing here removes anything, the user picks from the list.
//!
//! Removing ([`remove_items`]) re-reads the list and removes only what is
//! still on it, so a stale page or a forged form can't touch anything else.
//!
//! A download is left off the list while it downloads, while Denkeeper is
//! still handling it, and whenever one of its files is hardlinked to a file
//! in the library, is the source of a library file Denkeeper made by a
//! reflink (D216), or shares blocks on the disk with a library file, as a
//! reflink made by another tool does (D221), whatever its history says. A download nobody tracked
//! is listed only from a client copy that keeps to its own category,
//! label or directory: without one, the client lists everything it holds.
//!
//! Music > Library Import's leftovers (D198) are listed too: the copies of
//! an album's tracks it left where they were because the library has a
//! better one, or had the track already. One is listed, and removed,
//! only while its track has a library file other than it; a removed one
//! goes to the recycle bin when one is set.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use denkeeper_db::downloads::{self, DownloadOutcome, ReflinkedSource, TrackedState};
use denkeeper_db::music;
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::{ClientFolders, DownloadClientItem, RemoveData};

use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{Command, CommandError, HandlerResult};

use crate::import::recycle_bin;
use crate::import::shared_extents::{self, Filesystems, SharedIndex};
use crate::music_library_import::add_job;
use crate::music_library_import::folder_files::{self, KeptFolders};
use crate::search::grab::connect;

/// The client column's name for Music > Library Import's leftovers.
const MUSIC_LIBRARY: &str = "Music library";

/// Why an item is on the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupReason {
    /// Imported, but every file it gave has since been upgraded.
    Superseded,
    /// Imported, but its series, movie or artist was deleted.
    RemovedFromLibrary,
    /// Finished without any file imported (failed, ignored or all skipped).
    NeverImported,
    /// In the client's Denkeeper category or folder, but not grabbed or
    /// tracked by Denkeeper.
    Unknown,
    /// A file or folder in the download folders that no download in the
    /// client owns, such as a partial download left behind.
    Leftover,
    /// A copy of an album's track Music > Library Import left where it
    /// was: the library has a better copy of the track (D198).
    BetterCopy,
    /// A file Music > Library Import left where it was: the library had
    /// its track already, and an import never replaces one (D198).
    AlreadyInLibrary,
}

impl CleanupReason {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Superseded => "Superseded by an upgrade",
            Self::RemovedFromLibrary => "Removed from the library",
            Self::NeverImported => "Never imported",
            Self::Unknown => "Not grabbed by Denkeeper",
            Self::Leftover => "Leftover in the download folder",
            Self::BetterCopy => "A better copy is in the library",
            Self::AlreadyInLibrary => "The library already has this track",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CleanupItem {
    pub client_id: i32,
    pub client_name: String,
    /// The client's id for it; `None` for a leftover, which the client
    /// doesn't hold.
    pub download_id: Option<String>,
    pub title: String,
    /// As the client sees it (also where Denkeeper reads it).
    pub path: String,
    /// Bytes.
    pub size: i64,
    /// When the client got it, or a leftover's modification time.
    pub added: Option<SystemTime>,
    pub seed_ratio: Option<f64>,
    pub seeding_time: Option<Duration>,
    pub reason: CleanupReason,
    /// A Music > Library Import leftover's row; `None` for the download
    /// folders' items.
    pub leftover_id: Option<i64>,
}

impl CleanupItem {
    /// What the page sends back for it: `d:<client>:<download id>` for a
    /// download, `l:<client>:<path>` for a leftover, `m:<row>` for Music >
    /// Library Import's.
    #[must_use]
    pub fn key(&self) -> String {
        match (&self.download_id, self.leftover_id) {
            (_, Some(id)) => format!("m:{id}"),
            (Some(id), None) => format!("d:{}:{id}", self.client_id),
            (None, None) => format!("l:{}:{}", self.client_id, self.path),
        }
    }
}

/// The list, and what kept parts of it from being read (a client that
/// didn't answer, a folder this machine can't see).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CleanupList {
    pub items: Vec<CleanupItem>,
    pub problems: Vec<String>,
}

/// Why `item` could go, or `None` while it still serves (downloading,
/// being handled, or a file of it still in the library).
#[must_use]
pub fn reason_for(
    item: &DownloadClientItem,
    outcome: Option<&DownloadOutcome>,
) -> Option<CleanupReason> {
    if item.remaining_size > 0 {
        return None;
    }
    let Some(outcome) = outcome else {
        return Some(CleanupReason::Unknown);
    };
    if outcome.in_library > 0 {
        return None;
    }
    if outcome.imported > 0 {
        return Some(if outcome.has_item {
            CleanupReason::Superseded
        } else {
            CleanupReason::RemovedFromLibrary
        });
    }
    match outcome.state {
        TrackedState::Imported | TrackedState::Failed | TrackedState::Ignored => {
            Some(CleanupReason::NeverImported)
        }
        // Downloading, import pending or blocked: still the queue's.
        _ => None,
    }
}

/// Every library's download clients (each library's copy of a linked
/// client is its own row, with its own category and tracked downloads).
async fn all_clients(
    pool: &PgPool,
) -> Result<Vec<downloads::DownloadClientRow>, denkeeper_db::sqlx::Error> {
    let mut clients = Vec::new();
    for library in [
        denkeeper_profiles::Library::Series,
        denkeeper_profiles::Library::Movies,
        denkeeper_profiles::Library::Music,
    ] {
        clients.extend(downloads::download_clients(pool, library).await?);
    }
    Ok(clients)
}

/// Builds the list from every enabled download client of every library
/// (D181: the movies' and music's downloads too, not as strangers).
pub async fn cleanup_list(pool: &PgPool) -> Result<CleanupList, denkeeper_db::sqlx::Error> {
    cleanup_list_for(pool, None).await
}

/// A just deleted item's downloads, by the link (D130) of the client that
/// tracked each and its id there, upper case: the same download whichever
/// library's copy of that client lists it, and never another client's
/// download that happens to have the same id (D192).
type DeletedDownloads = HashSet<(i32, String)>;

/// What `RemoveDeletedDownloads` carries (D188, D192), read before the
/// item was deleted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DeletedItem {
    /// The tracking client's row id and the download's id, upper case.
    downloads: HashSet<(i32, String)>,
    /// The item's files: kept ones (deleted without its files) still
    /// protect the downloads hardlinked to them.
    files: Vec<String>,
}

impl DeletedItem {
    /// From the command's body: `downloads` as `{clientId, downloadId}`
    /// and `files` as full paths. A body of an older version (bare
    /// `downloadIds`) names no client, so it removes nothing.
    fn from_body(body: &serde_json::Value) -> Self {
        let downloads = body["downloads"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let client_id = i32::try_from(entry["clientId"].as_i64()?).ok()?;
                let download_id = entry["downloadId"].as_str()?.to_uppercase();
                Some((client_id, download_id))
            })
            .collect();
        let files = body["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_owned)
            .collect();
        Self { downloads, files }
    }
}

/// [`cleanup_list`], or with `deleted`, only a just deleted item's
/// downloads, listed as removed from the library even while they
/// download or wait for an import (D188). That list asks only the
/// clients that tracked them, skips the leftovers, and reads the
/// library's files for hardlinks only when a client still holds one of
/// them (D192).
async fn cleanup_list_for(
    pool: &PgPool,
    deleted: Option<&DeletedItem>,
) -> Result<CleanupList, denkeeper_db::sqlx::Error> {
    let mut list = download_list_for(pool, deleted).await?;
    if deleted.is_none() {
        list.items
            .extend(music_leftover_items(pool, Leftovers::List).await?);
    }
    Ok(list)
}

/// What reading Music > Library Import's leftovers may do to their rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leftovers {
    /// Only list them: the page's GET changes nothing.
    List,
    /// Also drop the rows that no longer serve, as a removal reads them.
    Prune,
}

/// Where a leftover's file stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnDisk {
    /// A file, there to remove.
    File,
    /// Nothing at its path any more.
    Gone,
    /// Something that can't be read or isn't a file: a broken link, a
    /// mount offline, a permission refused. Its row stays.
    OutOfReach,
}

/// Blocking.
fn on_disk(path: &Path) -> OnDisk {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => OnDisk::Gone,
        _ if path.is_file() => OnDisk::File,
        _ => OnDisk::OutOfReach,
    }
}

/// Music > Library Import's leftovers still on disk that may go, by path,
/// under the reason they were left for. With [`Leftovers::Prune`] the rows
/// of files gone from disk, and of files that may not go (a library file
/// now, or a copy of a track whose album or library file is gone), are
/// dropped; their files stay where they are. A file that can't be read
/// (a broken link, a mount offline) is left off the list and its row
/// kept.
async fn music_leftover_items(
    pool: &PgPool,
    leftovers: Leftovers,
) -> Result<Vec<CleanupItem>, denkeeper_db::sqlx::Error> {
    let rows = music::music_leftovers(pool).await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let paths: Vec<String> = rows.iter().map(|row| row.path.clone()).collect();
    let count = paths.len();
    // A failed check keeps every row: a file is never dropped unseen.
    let found: Vec<OnDisk> = tokio::task::spawn_blocking(move || {
        paths
            .iter()
            .map(|path| on_disk(Path::new(path)))
            .collect::<Vec<OnDisk>>()
    })
    .await
    .unwrap_or_else(|_| vec![OnDisk::OutOfReach; count]);
    let mut kept = Vec::new();
    let mut spent = Vec::new();
    for (row, found) in rows.into_iter().zip(found) {
        match found {
            OnDisk::File if row.spare => kept.push(row),
            OnDisk::OutOfReach => {}
            OnDisk::File | OnDisk::Gone => spent.push(row.id),
        }
    }
    if leftovers == Leftovers::Prune && !spent.is_empty() {
        music::delete_music_leftovers(pool, &spent).await?;
    }
    Ok(kept
        .into_iter()
        .map(|row| CleanupItem {
            client_id: 0,
            client_name: MUSIC_LIBRARY.to_owned(),
            download_id: None,
            title: Path::new(&row.path).file_name().map_or_else(
                || row.path.clone(),
                |name| name.to_string_lossy().into_owned(),
            ),
            path: row.path,
            size: row.size,
            added: Some(SystemTime::from(row.added)),
            seed_ratio: None,
            seeding_time: None,
            reason: leftover_reason(&row.reason),
            leftover_id: Some(row.id),
        })
        .collect())
}

/// The reason a leftover's row gives, as the list names it.
fn leftover_reason(stored: &str) -> CleanupReason {
    if stored == add_job::ALREADY_THERE {
        CleanupReason::AlreadyInLibrary
    } else {
        CleanupReason::BetterCopy
    }
}

/// The download clients' part of [`cleanup_list_for`].
async fn download_list_for(
    pool: &PgPool,
    deleted: Option<&DeletedItem>,
) -> Result<CleanupList, denkeeper_db::sqlx::Error> {
    let mut list = CleanupList::default();
    let mut found = Vec::new();
    let mappings = crate::downloads::path_mappings::path_mappings(pool).await?;
    let clients = all_clients(pool).await?;
    let deleted_downloads: Option<DeletedDownloads> = deleted.map(|deleted| {
        deleted
            .downloads
            .iter()
            .filter_map(|(client_id, download_id)| {
                let client = clients.iter().find(|client| client.id == *client_id)?;
                Some((client.link_id, download_id.clone()))
            })
            .collect()
    });
    for client in &clients {
        let definition = &client.definition;
        if !definition.enable {
            continue;
        }
        if let Some(deleted) = &deleted_downloads
            && !deleted
                .iter()
                .any(|(link_id, _)| *link_id == client.link_id)
        {
            continue;
        }
        let problem = |error: &dyn std::fmt::Display| format!("{}: {error}", definition.name);
        // Each copy with its own library's category and folder (D130, D177).
        let connection = match connect(client, client.library) {
            Ok(connection) => connection.with_path_mappings(mappings.clone()),
            Err(error) => {
                list.problems.push(problem(&error));
                continue;
            }
        };
        let items = connection.items().await;
        // The folders only serve the leftovers, which a deleted item's
        // removal doesn't list.
        let folders = if deleted_downloads.is_some() {
            Ok(ClientFolders::default())
        } else {
            connection.folders().await
        };
        let (items, folders) = match (items, folders) {
            (Ok(items), Ok(folders)) => (items, folders),
            (Err(error), _) | (_, Err(error)) => {
                list.problems.push(problem(&error));
                continue;
            }
        };
        let outcomes = downloads::download_outcomes(pool, client.id).await?;
        let tracked_paths = downloads::tracked_output_paths(pool, client.id).await?;
        found.push(ClientFindings {
            client_id: client.id,
            link_id: client.link_id,
            client_name: definition.name.clone(),
            own_category: connection.has_own_category(),
            items,
            folders,
            outcomes,
            tracked_paths,
        });
    }
    if found.is_empty() {
        return Ok(list);
    }
    let mut library = Vec::new();
    if let Some(deleted) = deleted {
        // No client holds one of them any more: nothing on disk to read.
        if !any_listed(&found, deleted_downloads.as_ref()) {
            return Ok(list);
        }
        library.extend(deleted.files.iter().cloned());
    }
    library.extend(downloads::library_file_paths(pool).await?);
    let roots: Vec<String> = denkeeper_db::library::root_folders(pool)
        .await?
        .into_iter()
        .chain(denkeeper_db::library::movie_root_folders(pool).await?)
        .map(|root| root.path)
        .chain(
            denkeeper_db::music::music_root_folders(pool)
                .await?
                .into_iter()
                .map(|root| root.path),
        )
        .collect();
    let reflinked = downloads::reflinked_sources(pool).await?;
    let checked = tokio::task::spawn_blocking(move || {
        check_on_disk(
            &found,
            &library,
            &roots,
            &reflinked,
            deleted_downloads.as_ref(),
        )
    })
    .await
    .unwrap_or_else(|error| CleanupList {
        items: Vec::new(),
        problems: vec![format!("Reading the download folders failed: {error}")],
    });
    list.items = checked.items;
    list.problems.extend(checked.problems);
    Ok(list)
}

/// What [`remove_items`] did, by title.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoveReport {
    pub removed: Vec<String>,
    /// Title and why.
    pub failed: Vec<String>,
    /// Keys no longer on the list (already gone, or now in use).
    pub skipped: usize,
    /// Planned in dry run mode instead (D178), counted: a run of
    /// thousands would otherwise name each in its message.
    pub planned: usize,
}

/// Removes the items of the current list whose [`CleanupItem::key`] is in
/// `keys`: downloads through their client with their data, leftovers as
/// files. Anything else in `keys` is skipped. The list is read again
/// here, and only here (the page's POST): the rows of Library Import
/// leftovers whose file is gone, or that may no longer go, are dropped,
/// and so are the recorded reflinks whose library file is gone (D216);
/// showing the list drops nothing.
pub async fn remove_items(
    pool: &PgPool,
    keys: &[String],
) -> Result<RemoveReport, denkeeper_db::sqlx::Error> {
    remove_items_of(pool, keys, None).await
}

/// [`remove_items`], posting its progress on the running command
/// `progress` as it goes.
async fn remove_items_of(
    pool: &PgPool,
    keys: &[String],
    progress: Option<i32>,
) -> Result<RemoveReport, denkeeper_db::sqlx::Error> {
    let mut left: Vec<String> = Vec::with_capacity(keys.len());
    for key in keys {
        if !left.contains(key) {
            left.push(key.clone());
        }
    }
    let total = left.len();
    let mut report = RemoveReport::default();
    loop {
        forget_gone_reflinks(pool).await?;
        let mut list = download_list_for(pool, None).await?;
        list.items
            .extend(music_leftover_items(pool, Leftovers::Prune).await?);
        // A long run reads the list again now and then, acting only on
        // what is still on it: a download imported or grabbed again
        // meanwhile isn't removed from under it (D261).
        let until = progress.map(|_| std::time::Instant::now() + RELIST_EVERY);
        let run = progress.map(|command| (command, total));
        left = remove_listed(pool, &list, &left, run, until, &mut report).await?;
        if left.is_empty() {
            return Ok(report);
        }
    }
}

/// How long a background run acts on one reading of the list.
const RELIST_EVERY: std::time::Duration = std::time::Duration::from_secs(120);

/// The most failures a report names; the rest are counted.
const FAILURES_NAMED: usize = 20;

/// `failures`, the first [`FAILURES_NAMED`] named.
fn failures_text(failures: &[String]) -> String {
    let mut text = failures
        .iter()
        .take(FAILURES_NAMED)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ");
    if failures.len() > FAILURES_NAMED {
        text.push_str(&format!("; and {} more", failures.len() - FAILURES_NAMED));
    }
    text
}

/// Items between two progress messages of [`clean_up_downloads`]: each
/// message notifies every open page.
const PROGRESS_EVERY: usize = 10;

/// The progress message after `done` of `total` items: "40 of 1953
/// done", with how many failed. Activity > Cleanup reads its leading
/// numbers for the bar ([`progress_counts`]).
pub fn progress_message(done: usize, total: usize, failed: usize) -> String {
    match failed {
        0 => format!("{done} of {total} done"),
        failed => format!("{done} of {total} done, {failed} not removed"),
    }
}

/// The `done` and `total` of a [`progress_message`]; `None` for any other
/// message (a finished command's report).
pub fn progress_counts(message: &str) -> Option<(usize, usize)> {
    let (done, rest) = message.split_once(" of ")?;
    let total = rest.split(' ').next()?;
    let done: usize = done.parse().ok()?;
    let total: usize = total.parse().ok()?;
    (rest.starts_with(&format!("{total} done")) && done <= total).then_some((done, total))
}

/// The body of `CleanUpDownloads` (D256): the confirmed items' keys.
pub fn clean_up_body(keys: &[String]) -> serde_json::Value {
    serde_json::json!({ "items": keys })
}

/// `CleanUpDownloads` (D256): removes the items Activity > Cleanup
/// confirmed, as [`remove_items`] does, posting how far it is every
/// [`PROGRESS_EVERY`] items. The keys are in the command, so a run cut
/// short (a restart) runs again: what it already removed is off the list
/// by then and counts as skipped.
pub async fn clean_up_downloads(pool: &PgPool, command: &Command) -> HandlerResult {
    let keys: Vec<String> = command
        .body
        .get("items")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|key| key.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let report = remove_items_of(pool, &keys, Some(command.id))
        .await
        .map_err(|error| CommandError::new(format!("Database error while cleaning up: {error}")))?;
    Ok(Some(report_message(&report)))
}

/// A finished cleanup in words: how many went, and each that didn't.
pub fn report_message(report: &RemoveReport) -> String {
    let mut message = format!("Removed {}", report.removed.len());
    if report.skipped > 0 {
        message.push_str(&format!(
            "; {} no longer on the list, left alone",
            report.skipped
        ));
    }
    if report.planned > 0 {
        message.push_str(&format!(
            "; dry run: {} planned, on System > Dry Run",
            report.planned
        ));
    }
    if !report.failed.is_empty() {
        message.push_str(&format!(
            "; not removed ({}): {}",
            report.failed.len(),
            failures_text(&report.failed)
        ));
    }
    message
}

/// Forgets the recorded reflinks (D216) whose library file is gone, under
/// its recorded path and any other ([`reflink_kept`]): they protect
/// nothing any more. A library file out of reach (a mount offline) keeps
/// its row.
async fn forget_gone_reflinks(pool: &PgPool) -> Result<(), denkeeper_db::sqlx::Error> {
    let recorded = downloads::reflinked_sources(pool).await?;
    if recorded.is_empty() {
        return Ok(());
    }
    let library = downloads::library_file_paths(pool).await?;
    let gone: Vec<String> = tokio::task::spawn_blocking(move || {
        let inodes: HashSet<Inode> = library
            .iter()
            .filter_map(|path| inode_and_size(Path::new(path)).map(|(inode, _)| inode))
            .collect();
        recorded
            .into_iter()
            .filter(|row| !reflink_kept(row, &inodes))
            .map(|row| row.library_path)
            .collect()
    })
    .await
    .unwrap_or_default();
    let forgotten = downloads::forget_reflinked_sources(pool, &gone).await?;
    if forgotten > 0 {
        tracing::info!(
            forgotten,
            "recorded reflinks of library files that are gone forgotten"
        );
    }
    Ok(())
}

/// Whether nothing is at `path` any more. Blocking.
/// Whether a recorded reflink still protects its download: a library file
/// has the reflink's identity (under any name: a rename keeps it), or its
/// recorded path is still there or out of reach (a mount offline).
/// Blocking.
fn reflink_kept(row: &ReflinkedSource, library: &HashSet<Inode>) -> bool {
    library.contains(&(row.library_dev, row.library_ino)) || !library_file_gone(&row.library_path)
}

/// Whether the library file at `path` is gone, not out of reach: nothing
/// is there, and the nearest folder above it that is there holds
/// something. A library mount offline leaves its mount point empty, so
/// its files answer "not found" while they still exist: as a disk scan
/// leaves a root folder that is missing or empty alone (D93), they are
/// not gone. Any other error reading the file or a folder above it keeps
/// it too. Blocking.
fn library_file_gone(path: &str) -> bool {
    use std::io::ErrorKind;
    let path = Path::new(path);
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        _ => return false,
    }
    for folder in path.ancestors().skip(1) {
        match std::fs::metadata(folder) {
            Ok(metadata) if metadata.is_dir() => {
                return std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            _ => return false,
        }
    }
    false
}

/// `RemoveDeletedDownloads` (D188), queued when a series, movie or artist
/// is deleted with its `downloads` (client and id) and `files`: those
/// downloads the cleanup list then holds are removed with their data, as
/// Activity > Cleanup removes them. One still hardlinked into the
/// library, or to a file the item kept, stays (D192).
pub async fn remove_deleted_downloads(pool: &PgPool, command: &Command) -> HandlerResult {
    let database = |error: denkeeper_db::sqlx::Error| {
        CommandError::new(format!("Database error while removing downloads: {error}"))
    };
    let deleted = DeletedItem::from_body(&command.body);
    if deleted.downloads.is_empty() {
        return Ok(Some("No downloads to remove".to_owned()));
    }
    let list = cleanup_list_for(pool, Some(&deleted))
        .await
        .map_err(database)?;
    // The list holds only the item's downloads.
    let keys: Vec<String> = list
        .items
        .iter()
        .filter(|item| item.download_id.is_some())
        .map(CleanupItem::key)
        .collect();
    let mut report = RemoveReport::default();
    remove_listed(pool, &list, &keys, None, None, &mut report)
        .await
        .map_err(database)?;
    for problem in &list.problems {
        tracing::warn!(%problem, "removing a deleted item's downloads");
    }
    let mut message = format!("Removed {} download(s)", report.removed.len());
    if report.planned > 0 {
        message.push_str(&format!("; dry run: {} planned", report.planned));
    }
    if !report.failed.is_empty() {
        message.push_str(&format!("; not removed: {}", failures_text(&report.failed)));
    }
    Ok(Some(message))
}

/// Queues `RemoveDeletedDownloads` for the downloads of the series, movie
/// or artist `id` (`library`: `series`, `movies` or `music`), in the
/// transaction that deletes it and before the delete clears their link;
/// nothing when the setting is off or it has none (D188). Each download
/// goes with its client, and the item's files with them: a file it kept
/// still protects the downloads hardlinked to it (D192).
///
/// # Errors
/// The database's.
pub(crate) async fn queue_deleted_downloads(
    connection: &mut denkeeper_db::sqlx::PgConnection,
    library: &str,
    id: i32,
) -> Result<(), denkeeper_db::sqlx::Error> {
    if !downloads::remove_deleted_downloads(&mut *connection).await? {
        return Ok(());
    }
    let item_downloads = downloads::item_downloads(&mut *connection, library, id).await?;
    if item_downloads.is_empty() {
        return Ok(());
    }
    let files = downloads::item_file_paths(&mut *connection, library, id).await?;
    let listed: Vec<serde_json::Value> = item_downloads
        .iter()
        .map(|download| {
            serde_json::json!({
                "clientId": download.client_id,
                "downloadId": download.download_id,
            })
        })
        .collect();
    let command = crate::command_queue::queued(
        command_names::REMOVE_DELETED_DOWNLOADS,
        serde_json::json!({ "downloads": listed, "files": files }),
    );
    denkeeper_db::commands::push_in(connection, &command).await?;
    Ok(())
}

/// Removes the items of `list` whose key is in `keys` (distinct) into
/// `report`; a key not on the list is skipped. A Library Import leftover
/// is read again first and skipped unless it may still go
/// ([`still_spare`]); it goes to the recycle bin when one is set. With
/// `progress` (the running command and the run's total), its message says
/// how far the run is. Past `until` it stops, returning the keys it
/// didn't reach.
async fn remove_listed(
    pool: &PgPool,
    list: &CleanupList,
    keys: &[String],
    progress: Option<(i32, usize)>,
    until: Option<std::time::Instant>,
    report: &mut RemoveReport,
) -> Result<Vec<String>, denkeeper_db::sqlx::Error> {
    let wanted: HashSet<&String> = keys.iter().collect();
    let mut chosen: Vec<(&CleanupItem, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in &list.items {
        let key = item.key();
        if wanted.contains(&key) && seen.insert(key.clone()) {
            chosen.push((item, key));
        }
    }
    report.skipped += keys.len().saturating_sub(chosen.len());
    let clients = all_clients(pool).await?;
    let mut kept_folders: Option<KeptFolders> = None;
    let mut bin: Option<LeftoverBin> = None;
    for (index, (item, _)) in chosen.iter().enumerate() {
        // Each reading removes at least one, so a run always ends.
        if index > 0 && until.is_some_and(|until| std::time::Instant::now() >= until) {
            return Ok(chosen[index..].iter().map(|(_, key)| key.clone()).collect());
        }
        let item = *item;
        if let Some((command, total)) = progress
            && index % PROGRESS_EVERY == 0
        {
            let done = report.removed.len() + report.failed.len() + report.skipped + report.planned;
            let message = progress_message(done.min(total), total, report.failed.len());
            // A missed update only leaves the bar behind.
            if let Err(error) = denkeeper_db::commands::progress(pool, command, &message).await {
                tracing::warn!(%error, "download cleanup progress not posted");
            }
        }
        if let Some(id) = item.leftover_id
            && !still_spare(pool, id, &item.path).await?
        {
            report.skipped += 1;
            continue;
        }
        let library = match item.leftover_id {
            Some(_) => Some(denkeeper_profiles::Library::Music),
            None => clients
                .iter()
                .find(|client| client.id == item.client_id)
                .map(|client| client.library),
        };
        let planned = crate::dry_run::Planned {
            library,
            kind: match &item.download_id {
                Some(_) => crate::dry_run::PlannedKind::RemoveDownload,
                None => crate::dry_run::PlannedKind::DeleteFile,
            },
            subject: &item.title,
            source: &item.path,
            target: "",
        };
        if crate::dry_run::instead(pool, &planned).await {
            report.planned += 1;
            continue;
        }
        let outcome = match (&item.download_id, item.leftover_id) {
            (Some(download_id), _) => remove_download(&clients, item.client_id, download_id).await,
            (None, Some(_)) => {
                let target = match bin.take() {
                    Some(target) => target,
                    None => LeftoverBin::of_settings(pool).await?,
                };
                let path = PathBuf::from(&item.path);
                let (folder, subfolder) = (target.folder.clone(), target.subfolder(&path));
                bin = Some(target);
                tokio::task::spawn_blocking(move || recycle_leftover(&folder, &path, &subfolder))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()))
            }
            (None, None) => {
                let target = match bin.take() {
                    Some(target) => target,
                    None => LeftoverBin::of_settings(pool).await?,
                };
                let folder = target.folder.clone();
                bin = Some(target);
                let path = PathBuf::from(&item.path);
                tokio::task::spawn_blocking(move || remove_path(&folder, &path))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()))
            }
        };
        match outcome {
            Ok(()) => {
                tracing::info!(title = %item.title, path = %item.path, reason = item.reason.label(), "removed in download cleanup");
                report.removed.push(item.title.clone());
                if let Some(id) = item.leftover_id {
                    music::delete_music_leftovers(pool, &[id]).await?;
                    // A disk scan may have recorded it as unmapped (D228).
                    music::delete_unmapped_track_file_at(&mut *pool.acquire().await?, &item.path)
                        .await?;
                    let kept = match kept_folders.take() {
                        Some(kept) => kept,
                        None => KeptFolders::of_library(pool).await?,
                    };
                    // The copy's folder goes once nothing of value is left.
                    if let Some(folder) = Path::new(&item.path).parent() {
                        folder_files::remove_if_spent(pool, folder, &kept).await;
                    }
                    kept_folders = Some(kept);
                }
            }
            Err(error) => {
                tracing::warn!(title = %item.title, %error, "download cleanup removal failed");
                report.failed.push(format!("{}: {error}", item.title));
            }
        }
    }
    Ok(Vec::new())
}

async fn remove_download(
    clients: &[downloads::DownloadClientRow],
    client_id: i32,
    download_id: &str,
) -> Result<(), String> {
    let client = clients
        .iter()
        .find(|client| client.id == client_id)
        .ok_or("its download client is gone")?;
    connect(client, client.library)
        .map_err(|error| error.to_string())?
        .remove(download_id, RemoveData::Delete)
        .await
        .map_err(|error| error.to_string())
}

/// Whether the Library Import leftover `id` may still go, read again
/// right before it is removed: its row is there for the same file, its
/// album is there, its track has a library file other than it, and it
/// isn't a library file itself (a disk scan's unmapped record of it
/// doesn't count, D228). One that may not go has its row dropped
/// and its file left.
async fn still_spare(
    pool: &PgPool,
    id: i64,
    path: &str,
) -> Result<bool, denkeeper_db::sqlx::Error> {
    let Some(row) = music::music_leftover(pool, id).await? else {
        return Ok(false);
    };
    if row.path != path {
        return Ok(false);
    }
    if !row.spare {
        tracing::info!(path = %row.path, "music library leftover kept: the library has no other copy of its track");
        music::delete_music_leftovers(pool, &[id]).await?;
    }
    Ok(row.spare)
}

/// Where removed Library Import leftovers go: the media management's
/// recycle bin (none set: deleted), under their folder relative to the
/// music root folder holding them, as a track file's goes.
struct LeftoverBin {
    folder: String,
    roots: Vec<PathBuf>,
}

impl LeftoverBin {
    async fn of_settings(pool: &PgPool) -> Result<Self, denkeeper_db::sqlx::Error> {
        let folder = crate::media_settings::media_management(pool)
            .await?
            .recycle_bin;
        let roots = music::music_root_folders(pool)
            .await?
            .into_iter()
            .map(|root| PathBuf::from(root.path))
            .collect();
        Ok(Self { folder, roots })
    }

    /// The file's folder under its root folder (`First/Opus`); outside
    /// every root folder, its folder's name.
    fn subfolder(&self, path: &Path) -> String {
        let Some(folder) = path.parent() else {
            return String::new();
        };
        self.roots
            .iter()
            .find_map(|root| folder.strip_prefix(root).ok())
            .or_else(|| folder.file_name().map(Path::new))
            .map(|relative| relative.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// Sends a Library Import leftover to the recycle bin `bin` under
/// `subfolder`, or deletes it when `bin` is empty; never a folder.
/// Blocking.
fn recycle_leftover(bin: &str, path: &Path, subfolder: &str) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if meta.is_dir() {
        return Err("it is a folder, not a file".to_owned());
    }
    recycle_bin::recycle_file(bin, path, subfolder).map_err(|error| error.to_string())
}

/// Sends a leftover file or folder of a download folder to the recycle
/// bin `bin`, or deletes it when `bin` is empty, as a deleted series'
/// folder goes; symlinks are moved or removed, not followed. Blocking.
fn remove_path(bin: &str, path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    let removed = if meta.is_dir() {
        recycle_bin::recycle_folder(bin, path)
    } else {
        recycle_bin::recycle_file(bin, path, "")
    };
    removed.map_err(|error| error.to_string())
}

/// What one client answered.
struct ClientFindings {
    client_id: i32,
    /// The client all libraries' copies share (D130): copies whose
    /// categories meet list the same downloads.
    link_id: i32,
    client_name: String,
    /// Whether the copy lists only its own category, label or directory
    /// ([`denkeeper_download::DownloadClient::has_own_category`]): without
    /// one, a download nobody tracked may be anyone's and isn't offered.
    own_category: bool,
    items: Vec<DownloadClientItem>,
    folders: ClientFolders,
    outcomes: Vec<DownloadOutcome>,
    /// Every download's output path Denkeeper ever tracked for this copy
    /// ([`downloads::tracked_output_paths`]).
    tracked_paths: Vec<String>,
}

/// Every library copy's outcome of each download, by its client's link
/// and id: a download is the same whichever copy of its client lists it
/// (D181), and each copy that tracked it has its say (D192).
fn outcomes_by_download(
    found: &[ClientFindings],
) -> std::collections::HashMap<(i32, &str), Vec<&DownloadOutcome>> {
    let mut outcomes: std::collections::HashMap<(i32, &str), Vec<&DownloadOutcome>> =
        std::collections::HashMap::new();
    for client in found {
        for outcome in &client.outcomes {
            outcomes
                .entry((client.link_id, outcome.download_id.as_str()))
                .or_default()
                .push(outcome);
        }
    }
    outcomes
}

/// [`reason_for`] over every copy's outcome of a download: a stranger
/// when no copy tracked it, else listed only when each copy lets it go,
/// with the first one's reason.
fn reason_of_all(item: &DownloadClientItem, tracked: &[&DownloadOutcome]) -> Option<CleanupReason> {
    let Some((first, rest)) = tracked.split_first() else {
        return reason_for(item, None);
    };
    let reason = reason_for(item, Some(*first))?;
    rest.iter()
        .all(|outcome| reason_for(item, Some(*outcome)).is_some())
        .then_some(reason)
}

/// Why the download `item` (as `client` lists it) is on the list.
/// With `deleted`, only a deleted item's downloads are, and those go
/// whatever their state once no copy's row has an item any more (D188):
/// one another library still wants stays (D192), and one no copy grabbed
/// (a stranger the poll matched to the item by its title) is never on it.
/// A download no copy tracked is offered only by a copy that keeps to its
/// own category: one without lists the client's other downloads too,
/// which may be anyone's.
fn download_reason(
    item: &DownloadClientItem,
    client: &ClientFindings,
    tracked: &[&DownloadOutcome],
    deleted: Option<&DeletedDownloads>,
) -> Option<CleanupReason> {
    let reason = match deleted {
        None => reason_of_all(item, tracked)?,
        Some(deleted) => {
            if !deleted.contains(&(client.link_id, item.download_id.to_uppercase()))
                || !tracked.iter().any(|outcome| outcome.grabbed)
            {
                return None;
            }
            reason_of_all(item, tracked).or_else(|| {
                (!tracked.is_empty() && tracked.iter().all(|outcome| !outcome.has_item))
                    .then_some(CleanupReason::RemovedFromLibrary)
            })?
        }
    };
    (reason != CleanupReason::Unknown || client.own_category).then_some(reason)
}

/// Whether any download of `found` is on the list (before the hardlink
/// check), so the library's files are worth reading.
fn any_listed(found: &[ClientFindings], deleted: Option<&DeletedDownloads>) -> bool {
    let outcomes = outcomes_by_download(found);
    found.iter().any(|client| {
        client.items.iter().any(|item| {
            let tracked = outcomes
                .get(&(client.link_id, item.download_id.as_str()))
                .map_or(&[][..], Vec::as_slice);
            download_reason(item, client, tracked, deleted).is_some()
        })
    })
}

/// The blocking part: drops items hardlinked into the library, that a
/// library file of `reflinked` was cloned from, or that share blocks with
/// a library file, and lists the leftovers
/// in each client's folders. With `deleted`, only those downloads, and no
/// leftovers.
fn check_on_disk(
    found: &[ClientFindings],
    library: &[String],
    roots: &[String],
    reflinked: &[ReflinkedSource],
    deleted: Option<&DeletedDownloads>,
) -> CleanupList {
    let linked = Linked::read(library, reflinked);
    // A root folder, a library file, and every folder holding one, by
    // path (D261): a library a download folder holds is never a
    // leftover, though its files are new to the library or out of reach.
    let mut held: HashSet<PathBuf> = HashSet::new();
    for path in roots.iter().chain(library) {
        for folder in Path::new(path).ancestors() {
            if !held.insert(folder.to_path_buf()) {
                break;
            }
        }
    }
    let mut list = CleanupList::default();
    // A download as every library's copy of its client tracked it:
    // listed once, and never as a stranger to one copy because another
    // grabbed it (D181).
    let outcomes = outcomes_by_download(found);
    let mut listed: HashSet<(i32, &str)> = HashSet::new();
    let mut leftovers: HashSet<PathBuf> = HashSet::new();
    // Every client copy's folders: an entry that is one, or holds one, is
    // never a leftover (a temp folder inside the completed one).
    let configured: Vec<PathBuf> = found
        .iter()
        .flat_map(|client| [&client.folders.completed, &client.folders.incomplete])
        .flatten()
        .map(PathBuf::from)
        .collect();
    for client in found {
        for item in &client.items {
            let tracked = outcomes
                .get(&(client.link_id, item.download_id.as_str()))
                .map_or(&[][..], Vec::as_slice);
            // Asked of each copy that lists it: a stranger one copy
            // without its own category can't offer, the copy whose
            // category holds it can.
            let Some(reason) = download_reason(item, client, tracked, deleted) else {
                continue;
            };
            if !listed.insert((client.link_id, item.download_id.as_str())) {
                continue;
            }
            if held.contains(Path::new(&item.output_path))
                || any_in(Path::new(&item.output_path), &linked)
            {
                continue;
            }
            list.items.push(CleanupItem {
                client_id: client.client_id,
                client_name: client.client_name.clone(),
                download_id: Some(item.download_id.clone()),
                title: item.title.clone(),
                path: item.output_path.clone(),
                size: item.total_size,
                added: item.added,
                seed_ratio: item.seed_ratio,
                seeding_time: item.seeding_time,
                reason,
                leftover_id: None,
            });
        }
        if deleted.is_some() {
            continue;
        }
        let owned: HashSet<PathBuf> = client
            .items
            .iter()
            .map(|item| PathBuf::from(&item.output_path))
            .chain(client.tracked_paths.iter().map(PathBuf::from))
            .collect();
        let names: HashSet<&str> = client
            .folders
            .all_names
            .iter()
            .map(String::as_str)
            .collect();
        let folders = [
            client.folders.completed.as_deref(),
            client.folders.incomplete.as_deref(),
        ];
        for folder in folders.into_iter().flatten() {
            let entries = match std::fs::read_dir(folder) {
                Ok(entries) => entries,
                Err(error) => {
                    list.problems.push(format!(
                        "{}: can't read {folder} here: {error}",
                        client.client_name
                    ));
                    continue;
                }
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                // Hidden files, and Transmission's `.part` and qBittorrent's
                // `.!qB` names.
                let base = name
                    .strip_suffix(".part")
                    .or_else(|| name.strip_suffix(".!qB"))
                    .unwrap_or(&name);
                if name.starts_with('.')
                    || leftovers.contains(&path)
                    || owned.contains(&path)
                    || names.contains(base)
                    || configured.iter().any(|folder| folder.starts_with(&path))
                    || held.contains(&path)
                    || any_in(&path, &linked)
                {
                    continue;
                }
                // Two copies of a client can share a folder: once.
                leftovers.insert(path.clone());
                list.items.push(CleanupItem {
                    client_id: client.client_id,
                    client_name: client.client_name.clone(),
                    download_id: None,
                    title: name,
                    path: path.to_string_lossy().into_owned(),
                    size: i64::try_from(size_of(&path)).unwrap_or(i64::MAX),
                    added: entry.metadata().and_then(|meta| meta.modified()).ok(),
                    seed_ratio: None,
                    seeding_time: None,
                    reason: CleanupReason::Leftover,
                    leftover_id: None,
                });
            }
        }
    }
    list
}

/// A file's identity on disk: hardlinks share it.
type Inode = (u64, u64);

/// A file's identity and its size in bytes, links followed.
#[cfg(unix)]
fn inode_and_size(path: &Path) -> Option<(Inode, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|meta| ((meta.dev(), meta.ino()), meta.len()))
}

/// Without inodes nothing counts as linked; the history alone decides.
#[cfg(not(unix))]
fn inode_and_size(_path: &Path) -> Option<(Inode, u64)> {
    None
}

/// The download files the library still needs.
#[derive(Debug, Default)]
struct Linked<'a> {
    /// The library files' own: a download file with one is hardlinked
    /// into the library.
    inodes: HashSet<Inode>,
    /// The sources recorded for the library files Denkeeper made by a
    /// reflink (D216), those whose library file is still there, with the
    /// size each had: a download file is one only at that size, as its
    /// inode number may since have gone to another file.
    reflinked: HashSet<(Inode, u64)>,
    /// The library's files, for [`Self::shared`].
    library: &'a [String],
    /// The blocks the library's files share with other files (D221), read
    /// the first time a download file shares some: a reflink made outside
    /// Denkeeper has no record.
    shared: OnceCell<SharedIndex>,
    /// Which filesystem each file's blocks are in, for [`Self::shared`].
    filesystems: OnceCell<Filesystems>,
}

impl<'a> Linked<'a> {
    /// Reads `library`'s files, and which library paths of `reflinked`
    /// are still there. Blocking.
    fn read(library: &'a [String], reflinked: &[ReflinkedSource]) -> Self {
        let inodes: HashSet<Inode> = library
            .iter()
            .filter_map(|path| inode_and_size(Path::new(path)).map(|(inode, _)| inode))
            .collect();
        let reflinked: HashSet<(Inode, u64)> = reflinked
            .iter()
            .filter(|row| reflink_kept(row, &inodes))
            .map(|row| ((row.source_dev, row.source_ino), row.source_size))
            .collect();
        Self {
            inodes,
            reflinked,
            library,
            shared: OnceCell::new(),
            filesystems: OnceCell::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.inodes.is_empty() && self.reflinked.is_empty()
    }

    /// Whether the file at `path` is one the library needs: hardlinked,
    /// reflinked by Denkeeper, or sharing blocks with a library file.
    fn holds(&self, path: &Path) -> bool {
        let Some((inode, size)) = inode_and_size(path) else {
            return false;
        };
        if self.inodes.contains(&inode) || self.reflinked.contains(&(inode, size)) {
            return true;
        }
        match shared_extents::sampled_spans(path, size) {
            Some(spans) if !spans.is_empty() => {
                let filesystem = self.filesystems().of(path, inode.0);
                self.shared().overlaps(filesystem, &spans)
            }
            _ => false,
        }
    }

    /// The mount table, read with the library's shared blocks: a btrfs
    /// subvolume's files are known by their filesystem, not their
    /// subvolume's device.
    fn filesystems(&self) -> &Filesystems {
        self.filesystems.get_or_init(Filesystems::read)
    }

    /// The library files' shared blocks, sampled from each file's middle
    /// as [`shared_extents::sampled_spans`] samples a download's.
    fn shared(&self) -> &SharedIndex {
        self.shared.get_or_init(|| {
            let mut index = SharedIndex::default();
            for path in self.library {
                let path = Path::new(path);
                if let Some(((dev, _), size)) = inode_and_size(path)
                    && let Some(spans) = shared_extents::sampled_spans(path, size)
                {
                    index.add(self.filesystems().of(path, dev), &spans);
                }
            }
            index.finish();
            index
        })
    }
}

/// Whether `path`, or any file under it, is one of `linked`.
fn any_in(path: &Path, linked: &Linked) -> bool {
    if linked.is_empty() {
        return false;
    }
    let mut pending = vec![path.to_path_buf()];
    while let Some(next) = pending.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&next) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&next) {
                pending.extend(entries.flatten().map(|entry| entry.path()));
            }
        } else if meta.is_file() && linked.holds(&next) {
            return true;
        }
    }
    false
}

/// Bytes in `path`, folders summed; symlinks aren't followed.
fn size_of(path: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![path.to_path_buf()];
    while let Some(next) = pending.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&next) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&next) {
                pending.extend(entries.flatten().map(|entry| entry.path()));
            }
        } else {
            total += meta.len();
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_download::DownloadItemStatus;

    #[test]
    fn progress_messages_read_back_and_reports_name_what_failed() {
        assert_eq!(progress_message(40, 1953, 0), "40 of 1953 done");
        assert_eq!(
            progress_message(40, 1953, 2),
            "40 of 1953 done, 2 not removed"
        );
        for (message, counts) in [
            ("40 of 1953 done", Some((40, 1953))),
            ("40 of 1953 done, 2 not removed", Some((40, 1953))),
            ("0 of 12 done", Some((0, 12))),
            ("Removed 60", None),
            ("13 of 12 done", None),
            ("one of 12 done", None),
            ("4 of 12 things", None),
        ] {
            assert_eq!(progress_counts(message), counts, "{message}");
        }
        let report = RemoveReport {
            removed: vec!["A".to_owned(), "B".to_owned()],
            failed: vec!["C: its download client is gone".to_owned()],
            skipped: 1,
            planned: 0,
        };
        assert_eq!(
            report_message(&report),
            "Removed 2; 1 no longer on the list, left alone; not removed (1): C: its download client is gone"
        );
        // D261: a dry run is counted, and a long failure list named in part.
        let many = RemoveReport {
            failed: (0..25).map(|n| format!("F{n}: refused")).collect(),
            planned: 1953,
            ..RemoveReport::default()
        };
        let message = report_message(&many);
        assert!(
            message.starts_with("Removed 0; dry run: 1953 planned, on System > Dry Run; not removed (25): F0: refused")
                && message.ends_with("F19: refused; and 5 more"),
            "{message}"
        );
        assert_eq!(report_message(&RemoveReport::default()), "Removed 0");
    }

    fn item(hash: &str, path: &str, remaining: i64) -> DownloadClientItem {
        DownloadClientItem {
            download_id: hash.to_owned(),
            title: hash.to_owned(),
            category: None,
            output_path: path.to_owned(),
            total_size: 10,
            remaining_size: remaining,
            remaining_time: None,
            seed_ratio: Some(1.5),
            added: None,
            seeding_time: None,
            status: DownloadItemStatus::Completed,
            message: None,
            can_be_removed: false,
            can_move_files: false,
            has_post_import_category: false,
            on_hold: false,
        }
    }

    fn outcome(
        hash: &str,
        state: TrackedState,
        series: bool,
        imported: i64,
        in_library: i64,
    ) -> DownloadOutcome {
        DownloadOutcome {
            download_id: hash.to_owned(),
            state,
            has_item: series,
            imported,
            in_library,
            grabbed: true,
        }
    }

    #[test]
    fn each_finished_download_gets_its_reason() {
        let done = item("A", "/d/A", 0);
        let cases = [
            (None, Some(CleanupReason::Unknown)),
            (Some(outcome("A", TrackedState::Imported, true, 2, 1)), None),
            (
                Some(outcome("A", TrackedState::Imported, true, 2, 0)),
                Some(CleanupReason::Superseded),
            ),
            (
                Some(outcome("A", TrackedState::Imported, false, 2, 0)),
                Some(CleanupReason::RemovedFromLibrary),
            ),
            (
                Some(outcome("A", TrackedState::Failed, true, 0, 0)),
                Some(CleanupReason::NeverImported),
            ),
            (
                Some(outcome("A", TrackedState::Ignored, true, 0, 0)),
                Some(CleanupReason::NeverImported),
            ),
            (
                Some(outcome("A", TrackedState::Imported, true, 0, 0)),
                Some(CleanupReason::NeverImported),
            ),
            (
                Some(outcome("A", TrackedState::ImportBlocked, true, 0, 0)),
                None,
            ),
            (
                Some(outcome("A", TrackedState::ImportPending, true, 0, 0)),
                None,
            ),
        ];
        for (outcome, expected) in cases {
            assert_eq!(reason_for(&done, outcome.as_ref()), expected, "{outcome:?}");
        }
        // Still downloading: never listed, tracked or not.
        assert_eq!(reason_for(&item("B", "/d/B", 5), None), None);
    }

    #[cfg(unix)]
    #[test]
    fn hardlinked_downloads_and_owned_folders_stay_off_the_list() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("downloads");
        let incomplete = root.path().join("incomplete");
        let library = root.path().join("library");
        for dir in [&downloads, &incomplete, &library] {
            std::fs::create_dir(dir).unwrap();
        }
        // Linked: a download whose file is also the library's.
        std::fs::create_dir(downloads.join("Linked")).unwrap();
        std::fs::write(downloads.join("Linked/e01.mkv"), b"video").unwrap();
        std::fs::hard_link(downloads.join("Linked/e01.mkv"), library.join("e01.mkv")).unwrap();
        // Old: superseded, its own copy only.
        std::fs::write(downloads.join("Old.mkv"), b"old video").unwrap();
        // Stray: no download owns it.
        std::fs::create_dir(downloads.join("Stray")).unwrap();
        std::fs::write(downloads.join("Stray/a.mkv"), b"1234").unwrap();
        std::fs::write(downloads.join(".hidden"), b"").unwrap();
        // In the incomplete folder: another category's torrent, and a stray part.
        std::fs::write(incomplete.join("Other.Show.mkv.part"), b"x").unwrap();
        std::fs::write(incomplete.join("Gone.mkv.part"), b"xy").unwrap();

        let path = |name: &str| downloads.join(name).to_string_lossy().into_owned();
        let found = [ClientFindings {
            client_id: 1,
            link_id: 1,
            client_name: "Transmission".to_owned(),
            own_category: true,
            items: vec![
                item("L", &path("Linked"), 0),
                item("O", &path("Old.mkv"), 0),
            ],
            folders: ClientFolders {
                completed: Some(downloads.to_string_lossy().into_owned()),
                incomplete: Some(incomplete.to_string_lossy().into_owned()),
                all_names: vec![
                    "Linked".to_owned(),
                    "Old.mkv".to_owned(),
                    "Other.Show.mkv".to_owned(),
                ],
                foreign_in_completed: Vec::new(),
            },
            outcomes: vec![
                outcome("L", TrackedState::Imported, true, 1, 0),
                outcome("O", TrackedState::Imported, true, 1, 0),
            ],
            tracked_paths: Vec::new(),
        }];
        let library = [library.join("e01.mkv").to_string_lossy().into_owned()];
        let list = check_on_disk(&found, &library, &[], &[], None);
        assert!(list.problems.is_empty(), "{:?}", list.problems);
        let mut shown: Vec<_> = list
            .items
            .iter()
            .map(|item| (item.title.as_str(), item.reason, item.size))
            .collect();
        shown.sort_by_key(|(title, _, _)| title.to_owned());
        assert_eq!(
            shown,
            [
                ("Gone.mkv.part", CleanupReason::Leftover, 2),
                ("O", CleanupReason::Superseded, 10),
                ("Stray", CleanupReason::Leftover, 4),
            ]
        );
    }

    #[test]
    fn keys_name_the_client_and_the_download_or_path() {
        let mut item = CleanupItem {
            client_id: 2,
            client_name: "T".to_owned(),
            download_id: Some("ABC".to_owned()),
            title: "x".to_owned(),
            path: "/d/x:y".to_owned(),
            size: 0,
            added: None,
            seed_ratio: None,
            seeding_time: None,
            reason: CleanupReason::Unknown,
            leftover_id: None,
        };
        assert_eq!(item.key(), "d:2:ABC");
        item.download_id = None;
        assert_eq!(item.key(), "l:2:/d/x:y");
        item.leftover_id = Some(7);
        assert_eq!(item.key(), "m:7", "a library import leftover by its row");
    }

    #[cfg(unix)]
    #[test]
    fn leftovers_are_removed_as_files_or_folders_without_following_links() {
        let root = tempfile::tempdir().unwrap();
        let keep = root.path().join("keep");
        std::fs::create_dir(&keep).unwrap();
        std::fs::write(keep.join("a.mkv"), b"x").unwrap();
        let folder = root.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("b.mkv"), b"x").unwrap();
        std::os::unix::fs::symlink(&keep, folder.join("link")).unwrap();
        let file = root.path().join("c.mkv.part");
        std::fs::write(&file, b"x").unwrap();
        remove_path("", &folder).unwrap();
        remove_path("", &file).unwrap();
        assert!(
            !folder.exists() && !file.exists(),
            "a folder and a file both go, the link with the folder"
        );
        assert!(keep.join("a.mkv").exists(), "the link's target stays");
        assert!(remove_path("", &file).is_err(), "already gone");

        // With a recycle bin, both go there instead.
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("b.mkv"), b"x").unwrap();
        std::fs::write(&file, b"x").unwrap();
        let bin_text = bin.to_string_lossy().into_owned();
        remove_path(&bin_text, &folder).unwrap();
        remove_path(&bin_text, &file).unwrap();
        assert!(
            bin.join("folder/b.mkv").exists() && bin.join("c.mkv.part").exists(),
            "recycled, not deleted"
        );
    }

    /// A known job folder the client no longer lists, a folder holding
    /// the temp folder and an unfinished qBittorrent file are never
    /// leftovers (the audit's J1, J2).
    #[test]
    fn known_and_configured_folders_are_no_leftovers() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("tv");
        std::fs::create_dir(&downloads).unwrap();
        // A job folder past a usenet client's capped history.
        std::fs::create_dir(downloads.join("Old.Job")).unwrap();
        std::fs::write(downloads.join("Old.Job/a.mkv"), b"1").unwrap();
        // The client's temp folder inside the completed one.
        std::fs::create_dir_all(downloads.join("temp/In.Progress")).unwrap();
        // An unfinished file of a listed torrent.
        std::fs::write(downloads.join("Listed.mkv.!qB"), b"12").unwrap();
        // A stranger, still offered.
        std::fs::write(downloads.join("Stray.mkv"), b"123").unwrap();
        let path = |name: &str| downloads.join(name).to_string_lossy().into_owned();
        let found = [ClientFindings {
            client_id: 1,
            link_id: 1,
            client_name: "qBittorrent".to_owned(),
            own_category: true,
            items: Vec::new(),
            folders: ClientFolders {
                completed: Some(path("")),
                incomplete: Some(path("temp")),
                all_names: vec!["Listed.mkv".to_owned(), "In.Progress".to_owned()],
                foreign_in_completed: Vec::new(),
            },
            outcomes: Vec::new(),
            tracked_paths: vec![path("Old.Job")],
        }];
        let list = check_on_disk(&found, &[], &[], &[], None);
        let shown: Vec<&str> = list.items.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(shown, ["Stray.mkv"], "only the stranger is offered");
    }

    #[test]
    fn a_folder_holding_a_library_is_no_leftover() {
        // D261: a root folder inside the client's folder, its files not
        // in the library yet, and a folder holding a library file that
        // can't be read here.
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("data");
        std::fs::create_dir_all(downloads.join("media/tv/Show")).unwrap();
        std::fs::write(downloads.join("media/tv/Show/e01.mkv"), b"1").unwrap();
        std::fs::create_dir_all(downloads.join("movies")).unwrap();
        std::fs::write(downloads.join("Stray.mkv"), b"123").unwrap();
        let path = |name: &str| downloads.join(name).to_string_lossy().into_owned();
        let found = [ClientFindings {
            client_id: 1,
            link_id: 1,
            client_name: "qBittorrent".to_owned(),
            own_category: true,
            items: Vec::new(),
            folders: ClientFolders {
                completed: Some(path("")),
                ..ClientFolders::default()
            },
            outcomes: Vec::new(),
            tracked_paths: Vec::new(),
        }];
        let shown = |library: &[String], roots: &[String]| -> Vec<String> {
            let mut shown: Vec<String> = check_on_disk(&found, library, roots, &[], None)
                .items
                .into_iter()
                .map(|item| item.title)
                .collect();
            shown.sort();
            shown
        };
        assert_eq!(
            shown(&[], &[]),
            ["Stray.mkv", "media", "movies"],
            "without the library, everything is a stranger"
        );
        assert_eq!(
            shown(&[path("movies/Gone (2001)/gone.mkv")], &[path("media/tv")]),
            ["Stray.mkv"],
            "a root folder's parent and a library file's folder stay"
        );
    }

    #[test]
    fn a_download_another_librarys_copy_tracked_is_no_stranger() {
        // D181: the shows' and the movies' copies of one client list the
        // same finished download; the movies' tracked it, and its movie
        // file is still in the library.
        let copy = |client_id, outcomes| ClientFindings {
            client_id,
            link_id: 7,
            client_name: "qBittorrent".to_owned(),
            own_category: true,
            items: vec![item("M", "/d/M", 0), item("S", "/d/S", 0)],
            folders: ClientFolders::default(),
            outcomes,
            tracked_paths: Vec::new(),
        };
        let found = [
            copy(1, Vec::new()),
            copy(2, vec![outcome("M", TrackedState::Imported, true, 1, 1)]),
        ];
        let list = check_on_disk(&found, &[], &[], &[], None);
        let listed: Vec<(&str, CleanupReason)> = list
            .items
            .iter()
            .map(|item| (item.title.as_str(), item.reason))
            .collect();
        assert_eq!(
            listed,
            [("S", CleanupReason::Unknown)],
            "M kept, S listed once"
        );
    }

    /// A copy without its own category lists the client's every download:
    /// it offers only what a copy tracked; a stranger is offered only by a
    /// copy whose category holds it.
    #[test]
    fn a_stranger_is_offered_only_from_a_copy_with_its_own_category() {
        let copy = |client_id, own_category: bool, items| ClientFindings {
            client_id,
            link_id: 7,
            client_name: "qBittorrent".to_owned(),
            own_category,
            items,
            folders: ClientFolders::default(),
            outcomes: if own_category {
                Vec::new()
            } else {
                vec![outcome("T", TrackedState::Failed, true, 0, 0)]
            },
            tracked_paths: Vec::new(),
        };
        let everything = [
            item("T", "/d/T", 0),
            item("S", "/d/S", 0),
            item("X", "/d/X", 0),
        ];
        let listed = |found: &[ClientFindings]| {
            check_on_disk(found, &[], &[], &[], None)
                .items
                .iter()
                .map(|item| (item.client_id, item.title.clone(), item.reason))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            listed(&[copy(1, false, everything.to_vec())]),
            [(1, "T".to_owned(), CleanupReason::NeverImported)],
            "no strangers from a copy without a category"
        );
        let found = [
            copy(1, false, Vec::from(everything)),
            copy(2, true, vec![item("S", "/d/S", 0)]),
        ];
        assert_eq!(
            listed(&found),
            [
                (1, "T".to_owned(), CleanupReason::NeverImported),
                (2, "S".to_owned(), CleanupReason::Unknown),
            ],
            "S from the copy whose category holds it; X is nobody's"
        );
    }

    #[test]
    fn an_unreadable_folder_is_a_problem_not_a_failure() {
        let found = [ClientFindings {
            client_id: 1,
            link_id: 1,
            client_name: "Transmission".to_owned(),
            own_category: true,
            items: Vec::new(),
            folders: ClientFolders {
                completed: Some("/no/such/folder".to_owned()),
                ..ClientFolders::default()
            },
            outcomes: Vec::new(),
            tracked_paths: Vec::new(),
        }];
        let list = check_on_disk(&found, &[], &[], &[], None);
        assert!(
            list.items.is_empty(),
            "a folder that can't be read lists nothing to clean up"
        );
        assert_eq!(list.problems.len(), 1);
        assert!(
            list.problems[0].contains("/no/such/folder"),
            "{:?}",
            list.problems
        );
    }

    /// D192: a deleted series' download that the movies' copy of the same
    /// client still tracks for a movie stays; one only the series tracked
    /// goes, still downloading; another client's download with the same
    /// id is never the series'.
    #[test]
    fn a_deleted_items_download_goes_only_when_no_copy_still_wants_it() {
        let copy = |client_id, link_id, outcomes| ClientFindings {
            client_id,
            link_id,
            client_name: "qBittorrent".to_owned(),
            own_category: true,
            items: vec![item("SHARED", "/d/SHARED", 0), item("OWN", "/d/OWN", 5)],
            folders: ClientFolders::default(),
            outcomes,
            tracked_paths: Vec::new(),
        };
        let found = [
            copy(
                1,
                7,
                vec![
                    outcome("SHARED", TrackedState::ImportPending, false, 0, 0),
                    outcome("OWN", TrackedState::Downloading, false, 0, 0),
                ],
            ),
            copy(
                2,
                7,
                vec![outcome("SHARED", TrackedState::ImportPending, true, 0, 0)],
            ),
            // Another client: same ids, not the series'.
            copy(3, 8, Vec::new()),
        ];
        let deleted: DeletedDownloads = [(7, "SHARED".to_owned()), (7, "OWN".to_owned())].into();
        assert!(
            any_listed(&found, Some(&deleted)),
            "a deleted item's download that no copy still wants is listed"
        );
        let list = check_on_disk(&found, &[], &[], &[], Some(&deleted));
        let listed: Vec<(i32, &str, CleanupReason)> = list
            .items
            .iter()
            .map(|item| (item.client_id, item.title.as_str(), item.reason))
            .collect();
        assert_eq!(
            listed,
            [(1, "OWN", CleanupReason::RemovedFromLibrary)],
            "the movie's download and the other client's stay"
        );
        let nothing_left: DeletedDownloads = [(7, "SHARED".to_owned())].into();
        assert!(
            !any_listed(&found, Some(&nothing_left)),
            "no disk read when nothing of the item's would go"
        );
    }

    /// D188: a download the poll only matched to the deleted item by its
    /// title (no copy grabbed it) is never removed with it, whatever its
    /// state; the grabbed one beside it goes.
    #[test]
    fn a_deleted_items_download_nobody_grabbed_stays() {
        let stranger = |state, imported| DownloadOutcome {
            grabbed: false,
            ..outcome("STRANGER", state, false, imported, 0)
        };
        for (state, imported) in [
            (TrackedState::Downloading, 0),
            (TrackedState::ImportPending, 0),
            (TrackedState::Imported, 1),
        ] {
            let found = [ClientFindings {
                client_id: 1,
                link_id: 1,
                client_name: "Transmission".to_owned(),
                own_category: true,
                items: vec![item("STRANGER", "/d/STRANGER", 0), item("OWN", "/d/OWN", 0)],
                folders: ClientFolders::default(),
                outcomes: vec![
                    stranger(state, imported),
                    outcome("OWN", TrackedState::ImportPending, false, 0, 0),
                ],
                tracked_paths: Vec::new(),
            }];
            let deleted: DeletedDownloads =
                [(1, "STRANGER".to_owned()), (1, "OWN".to_owned())].into();
            let list = check_on_disk(&found, &[], &[], &[], Some(&deleted));
            let listed: Vec<&str> = list.items.iter().map(|item| item.title.as_str()).collect();
            assert_eq!(listed, ["OWN"], "the stranger stays when {state:?}");
        }
    }

    /// D192: a deleted item's removal lists no leftovers, and a file the
    /// item kept still protects the download hardlinked to it.
    #[cfg(unix)]
    #[test]
    fn a_deleted_items_kept_files_protect_its_downloads() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("downloads");
        let kept = root.path().join("kept");
        std::fs::create_dir(&downloads).unwrap();
        std::fs::create_dir(&kept).unwrap();
        std::fs::write(downloads.join("Linked.mkv"), b"video").unwrap();
        std::fs::hard_link(downloads.join("Linked.mkv"), kept.join("e01.mkv")).unwrap();
        std::fs::write(downloads.join("Stray.mkv"), b"x").unwrap();
        let path = |name: &str| downloads.join(name).to_string_lossy().into_owned();
        let found = [ClientFindings {
            client_id: 1,
            link_id: 1,
            client_name: "Transmission".to_owned(),
            own_category: true,
            items: vec![item("L", &path("Linked.mkv"), 0)],
            folders: ClientFolders {
                completed: Some(downloads.to_string_lossy().into_owned()),
                ..ClientFolders::default()
            },
            outcomes: vec![outcome("L", TrackedState::Imported, false, 1, 0)],
            tracked_paths: Vec::new(),
        }];
        let deleted: DeletedDownloads = [(1, "L".to_owned())].into();
        let files = [kept.join("e01.mkv").to_string_lossy().into_owned()];
        let list = check_on_disk(&found, &files, &[], &[], Some(&deleted));
        assert!(list.items.is_empty(), "{:?}", list.items);
        let list = check_on_disk(&found, &[], &[], &[], Some(&deleted));
        let listed: Vec<&str> = list.items.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(listed, ["L"], "no leftovers, only the item's download");
    }

    /// D216: a download whose library copy Denkeeper made by a reflink
    /// stays off the list while the reflink's source is recorded at the
    /// download file's size and the library file is there. A plain copy
    /// stands in for the reflink: neither shares the download's inode.
    #[cfg(unix)]
    #[test]
    fn a_recorded_reflinks_download_stays_off_the_list() {
        use std::os::unix::fs::MetadataExt;
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("downloads");
        let library = root.path().join("library");
        std::fs::create_dir(&downloads).unwrap();
        std::fs::create_dir(&library).unwrap();
        let download = downloads.join("Cloned.mkv");
        let copy = library.join("e01.mkv");
        std::fs::write(&download, b"video").unwrap();
        std::fs::copy(&download, &copy).unwrap();
        let meta = std::fs::metadata(&download).unwrap();
        let found = [ClientFindings {
            client_id: 1,
            link_id: 1,
            client_name: "qBittorrent".to_owned(),
            own_category: true,
            items: vec![item("C", &download.to_string_lossy(), 0)],
            folders: ClientFolders::default(),
            // Its series deleted, its file kept in the library.
            outcomes: vec![outcome("C", TrackedState::Imported, false, 1, 0)],
            tracked_paths: Vec::new(),
        }];
        let copy_meta = std::fs::metadata(&copy).unwrap();
        let recorded_as = |path: &Path, size: u64, library: (u64, u64)| ReflinkedSource {
            library_path: path.to_string_lossy().into_owned(),
            source_dev: meta.dev(),
            source_ino: meta.ino(),
            source_size: size,
            library_dev: library.0,
            library_ino: library.1,
        };
        let recorded =
            |path: &Path, size: u64| recorded_as(path, size, (copy_meta.dev(), copy_meta.ino()));
        let listed_with = |files: &[String], reflinked: &[ReflinkedSource]| -> Vec<String> {
            check_on_disk(&found, files, &[], reflinked, None)
                .items
                .into_iter()
                .map(|item| item.title)
                .collect()
        };
        let files = [copy.to_string_lossy().into_owned()];
        let listed = |reflinked: &[ReflinkedSource]| -> Vec<String> {
            check_on_disk(&found, &files, &[], reflinked, None)
                .items
                .into_iter()
                .map(|item| item.title)
                .collect()
        };
        assert!(
            listed(&[recorded(&copy, meta.len())]).is_empty(),
            "the recorded reflink keeps its download"
        );
        assert_eq!(
            listed(&[]),
            ["C"],
            "unrecorded, a separate file protects nothing"
        );
        assert_eq!(
            listed(&[recorded(&copy, meta.len() + 1)]),
            ["C"],
            "another size: the inode number went to another file"
        );
        assert_eq!(
            listed(&[recorded_as(&library.join("gone.mkv"), meta.len(), (0, 0))]),
            ["C"],
            "a reflink whose library file is gone protects nothing"
        );
        // Renamed in the library: the recorded path is gone, the reflink's
        // own identity goes with it.
        let renamed = library.join("Show - S01E01.mkv");
        std::fs::rename(&copy, &renamed).unwrap();
        let now = [renamed.to_string_lossy().into_owned()];
        assert!(
            listed_with(&now, &[recorded(&copy, meta.len())]).is_empty(),
            "a renamed reflink still keeps its download"
        );
        assert_eq!(
            listed_with(&now, &[recorded_as(&copy, meta.len(), (0, 0))]),
            ["C"],
            "without its identity, a reflink renamed away protects nothing"
        );
    }

    /// A library mount offline (its mount point empty) answers "not
    /// found" for its files: their recorded reflinks stay until the
    /// folder above holds something without them.
    #[test]
    fn a_library_file_out_of_reach_is_not_gone() {
        let root = tempfile::tempdir().unwrap();
        let mount = root.path().join("mnt/tv");
        std::fs::create_dir_all(&mount).unwrap();
        let file = mount.join("Show/Season 1/e01.mkv");
        let path = file.to_string_lossy().into_owned();
        assert!(!library_file_gone(&path), "an empty mount point: offline");
        let row = ReflinkedSource {
            library_path: path.clone(),
            source_dev: 1,
            source_ino: 2,
            source_size: 5,
            library_dev: 0,
            library_ino: 0,
        };
        assert!(
            reflink_kept(&row, &HashSet::new()),
            "kept while the mount is offline"
        );
        std::fs::create_dir_all(mount.join("Other Show")).unwrap();
        assert!(
            library_file_gone(&path),
            "the mount holds other shows: the file is gone"
        );
        assert!(!reflink_kept(&row, &HashSet::new()), "then forgotten");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"video").unwrap();
        assert!(!library_file_gone(&path), "the file is there");
    }

    #[test]
    fn the_command_names_each_download_with_its_client() {
        let body = serde_json::json!({
            "downloads": [
                {"clientId": 3, "downloadId": "abc"},
                {"clientId": "x", "downloadId": "bad"},
            ],
            "files": ["/tv/Show/e01.mkv"],
        });
        let deleted = DeletedItem::from_body(&body);
        assert_eq!(deleted.downloads, HashSet::from([(3, "ABC".to_owned())]));
        assert_eq!(deleted.files, ["/tv/Show/e01.mkv"]);
        assert!(
            DeletedItem::from_body(&serde_json::json!({"downloadIds": ["ABC"]}))
                .downloads
                .is_empty(),
            "an older body names no client"
        );
    }
}
