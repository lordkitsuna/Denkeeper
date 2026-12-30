//! `/api/v5/settings/mediamanagement` (upstream's v5
//! `MediaManagementSettingsController`; D54): the options as JSON over
//! upstream's defaults, validated as upstream validates them. A `PUT`
//! changes only the fields it sends.

use std::path::Path as FilePath;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{MediaManagementSettingsResource, ValidationFailure};
use denkeeper_db::client_settings;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::{laid_over, read_body};
use crate::disk;
use crate::import::file_attributes;
use crate::import::media_files::is_video;
use crate::media_settings;

/// Upstream's `FileExtensions.ArchiveExtensions`.
const ARCHIVE_EXTENSIONS: [&str; 12] = [
    ".7z", ".bz2", ".gz", ".r00", ".rar", ".tar.bz2", ".tar.gz", ".tar", ".tb2", ".tbz2", ".tgz",
    ".zip",
];

pub async fn get(
    State(api): State<ApiState>,
) -> Result<Json<MediaManagementSettingsResource>, ApiError> {
    get_by_id(State(api), Path(1)).await
}

/// Upstream answers with the id asked (`GetResourceById`). A recycle bin
/// that can't be read (D212) shows as none: its placeholder is no path.
/// The health check says why, and nothing is deleted until a `PUT` names
/// the bin again.
pub async fn get_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<MediaManagementSettingsResource>, ApiError> {
    let mut settings = current(&api, id).await?;
    if media_settings::is_unreadable_bin(&settings.recycle_bin) {
        settings.recycle_bin = String::new();
    }
    Ok(Json(settings))
}

/// The stored settings a `PUT` is laid over, with the id asked; an
/// unreadable recycle bin stays its placeholder, so a body that leaves the
/// bin out is refused.
pub(crate) async fn current(
    api: &ApiState,
    id: i32,
) -> Result<MediaManagementSettingsResource, ApiError> {
    let mut settings = media_settings::media_management(&api.pool).await?;
    settings.id = id;
    Ok(settings)
}

/// An enum value as upstream names it, matched case-insensitively.
fn named(property: &str, sent: &str, names: &[&'static str]) -> Result<&'static str, ApiError> {
    names
        .iter()
        .copied()
        .find(|name| name.eq_ignore_ascii_case(sent.trim()))
        .ok_or_else(|| ApiError::BadRequest(format!("Invalid {property}: {sent}")))
}

fn rule(property: &str, code: &str, message: String, attempted: Value) -> ValidationFailure {
    ValidationFailure::rule(property, code, message, attempted)
}

/// Upstream's recycle bin validators, in its order: a valid path, writable,
/// not a root folder, existing, not above a root folder, not a system
/// folder, not a series' folder. Every library's root folders and series,
/// movie and artist folders count, not only the shows' (the movies' and
/// music's settings save through here too), and a bin above an item's
/// folder is refused as well: the daily cleanup deletes old files in it.
async fn recycle_bin_failure(
    api: &ApiState,
    bin: &str,
) -> Result<Option<ValidationFailure>, ApiError> {
    let fail = |code: &str, message: String| Some(rule("RecycleBin", code, message, json!(bin)));
    if !disk::is_valid_path(bin) {
        return Ok(fail("PathValidator", format!("Invalid Path: '{bin}'")));
    }
    let path = disk::clean_path(bin);
    let checked = path.clone();
    let (exists, writable) = tokio::task::spawn_blocking(move || {
        let exists = FilePath::new(&checked).is_dir();
        (exists, exists && disk::folder_writable(&checked))
    })
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))?;
    if exists && !writable {
        return Ok(fail(
            "FolderWritableValidator",
            format!(
                "Folder '{bin}' is not writable by user '{}'",
                disk::user_name()
            ),
        ));
    }
    let roots = crate::import::series_folder::all_root_folders(&api.pool).await?;
    if roots.iter().any(|root| disk::clean_path(root) == path) {
        return Ok(fail(
            "RootFolderValidator",
            format!("Path '{bin}' is already configured as a root folder"),
        ));
    }
    if !exists {
        return Ok(fail(
            "PathExistsValidator",
            format!("Path '{bin}' does not exist"),
        ));
    }
    if roots
        .iter()
        .any(|root| disk::is_parent_path(&path, &disk::clean_path(root)))
    {
        return Ok(fail(
            "RootFolderAncestorValidator",
            format!("Path '{bin}' is an ancestor of an existing root folder"),
        ));
    }
    // Not upstream's: a bin that is or holds a download client's folder
    // would have the daily cleanup delete downloads and seeding files
    // (the audit's J3).
    let clients = crate::import::source_folder::client_folders(&api.pool).await?;
    if let Some(folder) = clients.iter().find(|folder| {
        let folder = disk::clean_path(folder);
        folder == path || disk::is_parent_path(&path, &folder)
    }) {
        return Ok(fail(
            "DownloadClientFolderValidator",
            format!("Path '{bin}' is or holds the download client folder '{folder}'"),
        ));
    }
    if let Some((relation, folder)) = disk::system_folder(&path) {
        return Ok(fail(
            "SystemFolderValidator",
            format!("Path '{bin}' is {relation} system folder {folder}"),
        ));
    }
    let folders = crate::import::series_folder::folders_in_use(&api.pool).await?;
    if folders
        .iter()
        .any(|folder| disk::clean_path(folder) == path)
    {
        return Ok(fail(
            "SeriesPathValidator",
            format!("Path '{bin}' is already configured for another series"),
        ));
    }
    if folders
        .iter()
        .any(|folder| disk::is_parent_path(&path, &disk::clean_path(folder)))
    {
        return Ok(fail(
            "SeriesPathValidator",
            format!("Path '{bin}' is an ancestor of a series, movie or artist folder"),
        ));
    }
    Ok(None)
}

/// Upstream's rule on `userRejectedExtensions`: no archive or media file
/// extension.
fn rejected_extension_failures(sent: &str) -> Vec<ValidationFailure> {
    let extensions: Vec<String> = sent
        .split(',')
        .map(|extension| extension.trim_matches([' ', '.']))
        .filter(|extension| !extension.is_empty())
        .map(|extension| format!(".{extension}"))
        .collect();
    let archives: Vec<&str> = extensions
        .iter()
        .filter(|extension| {
            ARCHIVE_EXTENSIONS
                .iter()
                .any(|archive| archive.eq_ignore_ascii_case(extension))
        })
        .map(String::as_str)
        .collect();
    let media: Vec<&str> = extensions
        .iter()
        .filter(|extension| is_video(FilePath::new(&format!("x{extension}"))))
        .map(String::as_str)
        .collect();
    let mut failures = Vec::new();
    if !archives.is_empty() {
        failures.push(rule(
            "UserRejectedExtensions",
            "",
            format!(
                "Rejected extensions may not include valid archive extensions: {}",
                archives.join(", ")
            ),
            json!(sent),
        ));
    }
    if !media.is_empty() {
        failures.push(rule(
            "UserRejectedExtensions",
            "",
            format!(
                "Rejected extensions may not include valid media file extensions: {}",
                media.join(", ")
            ),
            json!(sent),
        ));
    }
    failures
}

/// 202 with the settings saved. The fields sent are laid over the stored
/// ones, so a field left out keeps its value (an omitted `recycleBin` had
/// turned the recycle bin off).
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let what = "media management settings";
    let sent: Value = read_body(&headers, &body, what)?;
    let stored = current(&api, id).await?;
    let mut request: MediaManagementSettingsResource = laid_over(&stored, &sent, what)?;
    request.download_propers_and_repacks = named(
        "downloadPropersAndRepacks",
        &request.download_propers_and_repacks,
        &["preferAndUpgrade", "doNotUpgrade", "doNotPrefer"],
    )?
    .to_owned();
    request.file_date = named(
        "fileDate",
        &request.file_date,
        &["none", "localAirDate", "utcAirDate"],
    )?
    .to_owned();
    request.rescan_after_refresh = named(
        "rescanAfterRefresh",
        &request.rescan_after_refresh,
        &["always", "afterManual", "never"],
    )?
    .to_owned();
    request.episode_title_required = named(
        "episodeTitleRequired",
        &request.episode_title_required,
        &["always", "bulkSeasonReleases", "never"],
    )?
    .to_owned();
    request.season_pack_upgrade = named(
        "seasonPackUpgrade",
        &request.season_pack_upgrade,
        &["all", "threshold", "any"],
    )?
    .to_owned();

    let mut failures = Vec::new();
    if request.recycle_bin_cleanup_days < 0 {
        failures.push(rule(
            "RecycleBinCleanupDays",
            "GreaterThanOrEqualValidator",
            "'Recycle Bin Cleanup Days' must be greater than or equal to '0'.".to_owned(),
            json!(request.recycle_bin_cleanup_days),
        ));
    }
    // Checked whether or not Set Permissions is on, as upstream's.
    if !request.chmod_folder.is_empty()
        && !file_attributes::is_valid_folder_mask(request.chmod_folder.trim())
    {
        failures.push(rule(
            "ChmodFolder",
            "FolderChmodValidator",
            "Must contain a valid Unix permissions octal".to_owned(),
            json!(request.chmod_folder),
        ));
    }
    let bin = request.recycle_bin.trim().to_owned();
    if media_settings::is_unreadable_bin(&request.recycle_bin)
        || (bin.is_empty() && media_settings::is_unreadable_bin(&stored.recycle_bin))
    {
        // Left out, or sent as the empty bin a GET shows, while the stored
        // one can't be read: keeping it would store the placeholder, and
        // none would delete permanently. A path must be named; "none" can be
        // chosen once the bin reads again.
        failures.push(rule(
            "RecycleBin",
            "",
            "The stored recycle bin can't be read: send recycleBin's path".to_owned(),
            Value::Null,
        ));
    } else if !bin.is_empty() {
        failures.extend(recycle_bin_failure(&api, &bin).await?);
    }
    if request.use_script_import
        && !request
            .script_import_path
            .as_deref()
            .is_some_and(disk::is_valid_path)
    {
        failures.push(rule(
            "ScriptImportPath",
            "PathValidator",
            format!(
                "Invalid Path: '{}'",
                request.script_import_path.as_deref().unwrap_or_default()
            ),
            json!(request.script_import_path),
        ));
    }
    if request.minimum_free_space_when_importing < 100 {
        failures.push(rule(
            "MinimumFreeSpaceWhenImporting",
            "GreaterThanOrEqualValidator",
            "'Minimum Free Space When Importing' must be greater than or equal to '100'."
                .to_owned(),
            json!(request.minimum_free_space_when_importing),
        ));
    }
    failures.extend(rejected_extension_failures(
        &request.user_rejected_extensions,
    ));
    if !(0.0..=100.0).contains(&request.season_pack_upgrade_threshold) {
        failures.push(rule(
            "SeasonPackUpgradeThreshold",
            "InclusiveBetweenValidator",
            format!(
                "'Season Pack Upgrade Threshold' must be between 0 and 100. You entered {}.",
                request.season_pack_upgrade_threshold
            ),
            json!(request.season_pack_upgrade_threshold),
        ));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    request.recycle_bin = if bin.is_empty() {
        bin
    } else {
        disk::clean_path(&bin)
    };
    request.id = 1;
    let stored =
        serde_json::to_value(&request).map_err(|error| ApiError::Internal(error.to_string()))?;
    client_settings::save_media_management_settings(&api.pool, &stored).await?;
    request.id = id;
    Ok((StatusCode::ACCEPTED, Json(request)).into_response())
}
