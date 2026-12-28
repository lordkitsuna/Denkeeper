//! System > Recycle Bin (D191; Sonarr #1984): what the recycle bin
//! holds, newest first; a file restored to its series', movie's or
//! artist's folder (then rescanned) or deleted; the bin emptied.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::json;

use crate::client_info::ClientInfo;
use crate::import::recycle_bin;
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// The most files the page lists; the rest are counted.
const SHOWN: usize = 500;

struct BinRow {
    relative: String,
    size: String,
    recycled: String,
    /// The library folder it goes back to, when one item's folder has
    /// the bin folder's name.
    restore_to: Option<String>,
}

#[derive(Template)]
#[template(path = "system_recycle_bin.html")]
struct RecycleBinPage {
    frame: PageFrame,
    here: String,
    bin: String,
    /// The settings' recycle bin can't be read (D212): which bin is meant
    /// is unknown, and nothing is deleted.
    unreadable: bool,
    notice: Option<String>,
    error: Option<String>,
    rows: Vec<BinRow>,
    total: usize,
    total_size: String,
}

#[derive(Debug, Deserialize)]
pub struct BinQuery {
    done: Option<String>,
    count: Option<usize>,
    error: Option<String>,
}

/// `GET /system/recyclebin`.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<BinQuery>,
) -> Response {
    let bin = match configured_bin(&ui).await {
        Ok(bin) => bin,
        Err(response) => return *response,
    };
    let unreadable = crate::media_settings::is_unreadable_bin(&bin);
    let bin = if unreadable { String::new() } else { bin };
    let folders = match item_folders(&ui).await {
        Ok(folders) => folders,
        Err(response) => return *response,
    };
    let listed = if bin.is_empty() {
        Ok(Vec::new())
    } else {
        let path = PathBuf::from(&bin);
        tokio::task::spawn_blocking(move || recycle_bin::bin_files(&path))
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())))
    };
    let (files, read_error) = match listed {
        Ok(files) => (files, None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Vec::new(), None),
        Err(error) => (
            Vec::new(),
            Some(format!("The recycle bin can't be read: {error}")),
        ),
    };
    let total = files.len();
    let total_size = format_bytes(
        files
            .iter()
            .map(|file| i64::try_from(file.size).unwrap_or(i64::MAX))
            .fold(0_i64, i64::saturating_add),
    );
    let rows = files
        .into_iter()
        .take(SHOWN)
        .map(|file| BinRow {
            restore_to: restore_target(&folders, &file.relative)
                .map(|(_, target)| target.to_string_lossy().into_owned()),
            relative: file.relative,
            size: format_bytes(i64::try_from(file.size).unwrap_or(i64::MAX)),
            recycled: DateTime::<Local>::from(file.recycled)
                .format("%Y-%m-%d %H:%M")
                .to_string(),
        })
        .collect();
    let notice = match query.done.as_deref() {
        Some("restored") => Some("Restored; its folder is being rescanned.".to_owned()),
        Some("deleted") => Some("Deleted.".to_owned()),
        Some("emptied") => Some(format!(
            "Removed {} file(s) from the recycle bin.",
            query.count.unwrap_or_default()
        )),
        _ => None,
    };
    let page = RecycleBinPage {
        frame: PageFrame::new(&ui, &viewer, "Recycle Bin", "/system/recyclebin"),
        here: format!("{}/system/recyclebin", ui.url_base),
        bin,
        unreadable,
        notice,
        // A key for one of the fixed texts: a link can't put its own
        // words on the page (D192).
        error: query
            .error
            .as_deref()
            .and_then(BinError::from_key)
            .map(|error| error.message().to_owned())
            .or(read_error),
        rows,
        total,
        total_size,
    };
    page_frame::render(&page, StatusCode::OK)
}

#[derive(Debug, Deserialize)]
pub struct FileForm {
    path: String,
}

/// `POST /system/recyclebin/restore`: the file back into its item's
/// folder, under its path there, then that item rescanned. Refused when
/// no single item's folder has the bin folder's name or a file is
/// already there; and, as a delete is, without a bin or with one that
/// holds a library folder (D192).
pub async fn restore(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<FileForm>,
) -> Response {
    let bin = match checked_bin(&ui).await {
        Ok(bin) => bin,
        Err(response) => return *response,
    };
    let folders = match item_folders(&ui).await {
        Ok(folders) => folders,
        Err(response) => return *response,
    };
    let Some((item, target)) = restore_target(&folders, &form.path) else {
        return back(&ui, Err(BinError::NoItemFolder));
    };
    let planned = crate::dry_run::Planned {
        library: None,
        kind: crate::dry_run::PlannedKind::Import,
        subject: "Restored from the recycle bin",
        source: &form.path,
        target: &target.to_string_lossy(),
    };
    if crate::dry_run::instead(&ui.pool, &planned).await {
        return back(&ui, Err(BinError::DryRun));
    }
    let moved = {
        // Not beside a rescan, rename or import of that folder (D181).
        let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
        let relative = form.path.clone();
        let to = target.clone();
        tokio::task::spawn_blocking(move || recycle_bin::restore(Path::new(&bin), &relative, &to))
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())))
    };
    if let Err(error) = moved {
        tracing::warn!(file = %form.path, to = %target.display(), %error, "not restored from the recycle bin");
        let reason = match error.kind() {
            std::io::ErrorKind::AlreadyExists => BinError::Taken,
            std::io::ErrorKind::InvalidInput | std::io::ErrorKind::NotFound => BinError::NotInBin,
            _ => BinError::NotRestored,
        };
        return back(&ui, Err(reason));
    }
    tracing::info!(file = %form.path, to = %target.display(), "restored from the recycle bin");
    let (path, body) = match item.library {
        ItemLibrary::Series => (
            "/api/v5/command",
            json!({"name": command_names::RESCAN_SERIES, "seriesId": item.id}),
        ),
        ItemLibrary::Movies => (
            "/api/v3/command",
            json!({"name": command_names::RESCAN_MOVIE, "movieId": item.id}),
        ),
        ItemLibrary::Music => (
            "/api/v1/command",
            json!({"name": command_names::RESCAN_FOLDERS, "artistIds": [item.id]}),
        ),
    };
    if let Err(error) = ui
        .api()
        .send(Method::POST, path, Some(&body), Some(&client))
        .await
    {
        tracing::warn!(error = %error.summary(), "rescan after a restore not queued");
    }
    back(&ui, Ok("restored"))
}

/// `POST /system/recyclebin/delete`: one file, for good.
pub async fn delete(State(ui): State<UiState>, Form(form): Form<FileForm>) -> Response {
    let bin = match checked_bin(&ui).await {
        Ok(bin) => bin,
        Err(response) => return *response,
    };
    let planned = crate::dry_run::Planned {
        library: None,
        kind: crate::dry_run::PlannedKind::DeleteFile,
        subject: "Deleted from the recycle bin",
        source: &form.path,
        target: "",
    };
    if crate::dry_run::instead(&ui.pool, &planned).await {
        return back(&ui, Err(BinError::DryRun));
    }
    let relative = form.path.clone();
    let deleted =
        tokio::task::spawn_blocking(move || recycle_bin::delete(Path::new(&bin), &relative))
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())));
    match deleted {
        Ok(()) => back(&ui, Ok("deleted")),
        Err(error) => {
            tracing::warn!(file = %form.path, %error, "not deleted from the recycle bin");
            let reason = match error.kind() {
                std::io::ErrorKind::InvalidInput | std::io::ErrorKind::NotFound => {
                    BinError::NotInBin
                }
                _ => BinError::NotDeleted,
            };
            back(&ui, Err(reason))
        }
    }
}

/// `POST /system/recyclebin/empty`: everything in the bin, whatever its
/// age (the daily cleanup only takes what is older than the setting).
pub async fn empty(State(ui): State<UiState>) -> Response {
    let bin = match checked_bin(&ui).await {
        Ok(bin) => bin,
        Err(response) => return *response,
    };
    let planned = crate::dry_run::Planned {
        library: None,
        kind: crate::dry_run::PlannedKind::EmptyRecycleBin,
        subject: "Every file",
        source: &bin,
        target: "",
    };
    if crate::dry_run::instead(&ui.pool, &planned).await {
        return back(&ui, Err(BinError::DryRun));
    }
    let emptied = tokio::task::spawn_blocking(move || {
        recycle_bin::clean_up(Path::new(&bin), 0, SystemTime::now())
    })
    .await
    .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())));
    match emptied {
        Ok(count) => Redirect::to(&format!(
            "{}/system/recyclebin?done=emptied&count={count}",
            ui.url_base
        ))
        .into_response(),
        Err(error) => {
            tracing::warn!(%error, "recycle bin not emptied");
            back(&ui, Err(BinError::NotEmptied))
        }
    }
}

/// Why an action wasn't done, as the page's `?error=` key: each a fixed
/// text, so a link can't put its own words on the page (D192). The
/// details go to the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinError {
    NoBin,
    BinHoldsLibrary,
    NoItemFolder,
    NotInBin,
    Taken,
    DryRun,
    NotRestored,
    NotDeleted,
    NotEmptied,
}

impl BinError {
    const ALL: [Self; 9] = [
        Self::NoBin,
        Self::BinHoldsLibrary,
        Self::NoItemFolder,
        Self::NotInBin,
        Self::Taken,
        Self::DryRun,
        Self::NotRestored,
        Self::NotDeleted,
        Self::NotEmptied,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::NoBin => "no-bin",
            Self::BinHoldsLibrary => "bin-holds-library",
            Self::NoItemFolder => "no-item-folder",
            Self::NotInBin => "not-in-bin",
            Self::Taken => "taken",
            Self::DryRun => "dry-run",
            Self::NotRestored => "not-restored",
            Self::NotDeleted => "not-deleted",
            Self::NotEmptied => "not-emptied",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|error| error.key() == key)
    }

    fn message(self) -> &'static str {
        match self {
            Self::NoBin => "No recycle bin is set",
            Self::BinHoldsLibrary => {
                "The recycle bin holds a library folder: choose another recycle bin"
            }
            Self::NoItemFolder => "No series, movie or artist folder has this file's folder name",
            Self::NotInBin => "Not a file in the recycle bin",
            Self::Taken => "Not restored: a file is already there",
            Self::DryRun => crate::dry_run::NOT_DONE,
            Self::NotRestored => "Not restored; the log says why",
            Self::NotDeleted => "Not deleted; the log says why",
            Self::NotEmptied => "Not emptied; the log says why",
        }
    }
}

fn back(ui: &UiState, outcome: Result<&str, BinError>) -> Response {
    let query = match outcome {
        Ok(done) => format!("done={done}"),
        Err(error) => format!("error={}", error.key()),
    };
    Redirect::to(&format!("{}/system/recyclebin?{query}", ui.url_base)).into_response()
}

/// The bin the media management settings name, trimmed; empty for none.
async fn configured_bin(ui: &UiState) -> Result<String, Box<Response>> {
    crate::media_settings::media_management(&ui.pool)
        .await
        .map(|settings| settings.recycle_bin.trim().to_owned())
        .map_err(|error| Box::new(page_frame::server_error(&error)))
}

/// [`configured_bin`] for deleting and restoring: refused without a bin
/// (never one relative to the working folder, D192) or when the bin
/// holds a library folder, as the daily cleanup refuses (D181).
async fn checked_bin(ui: &UiState) -> Result<String, Box<Response>> {
    let bin = configured_bin(ui).await?;
    if bin.is_empty() {
        return Err(Box::new(back(ui, Err(BinError::NoBin))));
    }
    match recycle_bin::library_folder_in(&ui.pool, &bin).await {
        Ok(None) => Ok(bin),
        Ok(Some(folder)) => {
            tracing::warn!(%bin, %folder, "the recycle bin holds a library folder");
            Err(Box::new(back(ui, Err(BinError::BinHoldsLibrary))))
        }
        Err(error) => Err(Box::new(page_frame::server_error(&error))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemLibrary {
    Series,
    Movies,
    Music,
}

#[derive(Debug, Clone)]
struct ItemFolder {
    library: ItemLibrary,
    id: i32,
    path: PathBuf,
}

async fn item_folders(ui: &UiState) -> Result<Vec<ItemFolder>, Box<Response>> {
    let rows = denkeeper_db::library::item_folders(&ui.pool)
        .await
        .map_err(|error| Box::new(page_frame::server_error(&error)))?;
    Ok(rows
        .into_iter()
        .filter_map(|(library, id, path)| {
            let library = match library.as_str() {
                "series" => ItemLibrary::Series,
                "movies" => ItemLibrary::Movies,
                "music" => ItemLibrary::Music,
                _ => return None,
            };
            Some(ItemFolder {
                library,
                id,
                path: PathBuf::from(path),
            })
        })
        .collect())
}

/// Where a bin file goes back to: the bin keeps files under their item
/// folder's name (upstream's subfolder), so the one item whose folder has
/// that name, and the rest of the path below it. `None` when no item or
/// several have it, or the path is the bare folder.
fn restore_target<'a>(
    folders: &'a [ItemFolder],
    relative: &str,
) -> Option<(&'a ItemFolder, PathBuf)> {
    let path = Path::new(relative);
    // Only plain names: never `..`, a root or a prefix leading elsewhere.
    if !path
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let mut parts = path.components();
    let first = parts.next()?.as_os_str().to_owned();
    let rest = parts.as_path();
    if rest.as_os_str().is_empty() {
        return None;
    }
    let mut matching = folders
        .iter()
        .filter(|folder| folder.path.file_name() == Some(first.as_os_str()));
    let item = matching.next()?;
    if matching.next().is_some() {
        return None;
    }
    Some((item, item.path.join(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(library: ItemLibrary, id: i32, path: &str) -> ItemFolder {
        ItemFolder {
            library,
            id,
            path: PathBuf::from(path),
        }
    }

    #[test]
    fn a_file_goes_back_to_the_one_item_with_its_folder_name() {
        let folders = [
            folder(ItemLibrary::Series, 1, "/tv/Possible Agents"),
            folder(ItemLibrary::Movies, 2, "/movies/Possible Heist (2021)"),
            folder(ItemLibrary::Series, 3, "/tv/Twins"),
            folder(ItemLibrary::Movies, 4, "/movies/Twins"),
        ];
        let (item, target) = restore_target(
            &folders,
            "Possible Agents/Season 1/Possible Agents - S01E01.mkv",
        )
        .unwrap();
        assert_eq!(item.id, 1);
        assert_eq!(
            target,
            Path::new("/tv/Possible Agents/Season 1/Possible Agents - S01E01.mkv")
        );
        let (item, _) = restore_target(&folders, "Possible Heist (2021)/movie.mkv").unwrap();
        assert_eq!(item.library, ItemLibrary::Movies);
        assert!(
            restore_target(&folders, "Twins/x.mkv").is_none(),
            "two items: unsure"
        );
        assert!(
            restore_target(&folders, "Gone Show/x.mkv").is_none(),
            "deleted item"
        );
        assert!(
            restore_target(&folders, "loose.mkv").is_none(),
            "a file outside every item's folder has no target"
        );
        assert!(
            restore_target(&folders, "Possible Agents/../../etc/passwd").is_none(),
            "never outside the item's folder"
        );
        assert!(
            restore_target(&folders, "/Possible Agents/x.mkv").is_none(),
            "an absolute path has no target"
        );
    }

    #[test]
    fn error_keys_name_fixed_texts_only() {
        for error in BinError::ALL {
            assert_eq!(BinError::from_key(error.key()), Some(error), "{error:?}");
            assert!(!error.message().is_empty(), "{error:?}");
        }
        assert_eq!(BinError::from_key("Click here: evil.example"), None);
        assert_eq!(BinError::from_key(""), None);
    }
}
