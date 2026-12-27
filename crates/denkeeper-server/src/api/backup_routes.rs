//! `/api/v5/system/backup` (upstream's v5 `BackupController`; D60, D61):
//! the backups on disk, deleting one and restoring one. Backups are made
//! by the `Backup` command.

use std::path::PathBuf;

use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use denkeeper_api::{BackupResource, BackupRestoreErrorResource, BackupRestoreResource};
use tokio::io::AsyncWriteExt;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::backup::{self, Backup};
use crate::backup_restore;

async fn backups(api: &ApiState) -> Result<(PathBuf, Vec<Backup>), ApiError> {
    let settings = backup::settings(&api.pool).await?;
    let root = backup::root_folder(settings.backup_folder.as_deref());
    tokio::task::spawn_blocking(move || {
        let backups = backup::list(&root);
        (root, backups)
    })
    .await
    .map_err(|error| ApiError::Internal(format!("backup listing failed: {error}")))
}

/// Newest first.
pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<BackupResource>>, ApiError> {
    let (_, backups) = backups(&api).await?;
    Ok(Json(
        backups
            .into_iter()
            .map(|backup| BackupResource {
                id: backup.id(),
                path: format!("/backup/{}/{}", backup.kind.as_str(), backup.name),
                kind: backup.kind.as_str().to_owned(),
                name: backup.name,
                size: backup.size,
                time: backup.time,
            })
            .collect(),
    ))
}

/// Radarr's delete answers 200 (D169).
pub async fn delete_v3(state: State<ApiState>, id: Path<i32>) -> Result<StatusCode, ApiError> {
    delete(state, id).await.map(|_| StatusCode::OK)
}

/// 404 for an id no backup has, or a file already gone.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    let (root, backups) = backups(&api).await?;
    let backup = backups
        .into_iter()
        .find(|backup| backup.id() == id)
        .ok_or(ApiError::NotFound)?;
    let file = backup::file(&root, &backup);
    let planned = crate::dry_run::Planned {
        library: None,
        kind: crate::dry_run::PlannedKind::DeleteBackup,
        subject: &backup.name,
        source: &file.to_string_lossy(),
        target: "",
    };
    if crate::dry_run::instead(&api.pool, &planned).await {
        return Ok(StatusCode::NO_CONTENT);
    }
    match tokio::fs::remove_file(&file).await {
        Ok(()) => {
            tracing::info!(backup = %backup.name, "backup deleted");
            Ok(StatusCode::NO_CONTENT)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(ApiError::NotFound),
        Err(error) => Err(ApiError::Internal(format!(
            "unable to delete {}: {error}",
            file.display()
        ))),
    }
}

/// 400 with upstream's error body.
fn refused(error: impl ToString) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(BackupRestoreErrorResource {
            error: error.to_string(),
        }),
    )
        .into_response()
}

/// Stages `zip` in the server's staging folder.
async fn restore_file(api: &ApiState, zip: PathBuf) -> Response {
    // Dry run (D178): a restore can't be staged, nor kept for later.
    if crate::dry_run::active() {
        return refused(crate::dry_run::NOT_DONE);
    }
    let staging = api.folders.restore_staging().to_path_buf();
    let staged =
        tokio::task::spawn_blocking(move || backup_restore::stage_running(&zip, &staging)).await;
    match staged {
        Ok(Ok(_)) => Json(BackupRestoreResource {
            restart_required: true,
        })
        .into_response(),
        Ok(Err(error)) => refused(error),
        Err(error) => ApiError::Internal(format!("restore task failed: {error}")).into_response(),
    }
}

/// Puts back a listed backup's config file and stages its dump for the
/// next start (D61); the caller restarts, as upstream's UI does. 400 when
/// the backup can't be restored here.
pub async fn restore(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Response, ApiError> {
    let (root, backups) = backups(&api).await?;
    let backup = backups
        .into_iter()
        .find(|backup| backup.id() == id)
        .ok_or(ApiError::NotFound)?;
    Ok(restore_file(&api, backup::file(&root, &backup)).await)
}

/// Saves the form's first file, a `.zip`, in the staging folder `staging`
/// under a name of its own (two uploads at once don't share one); the
/// caller removes it. The reason when there is none to save.
pub(crate) async fn receive_upload(
    form: &mut Multipart,
    staging: &std::path::Path,
) -> Result<PathBuf, String> {
    if crate::dry_run::active() {
        return Err(crate::dry_run::NOT_DONE.to_owned());
    }
    let mut field = form
        .next_field()
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "file must be provided".to_owned())?;
    let is_zip = field
        .file_name()
        .and_then(|name| std::path::Path::new(name).extension())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
    if !is_zip {
        return Err("Invalid extension, must be one of: .zip".to_owned());
    }
    let upload = backup_restore::upload_file(staging);
    let written = async {
        tokio::fs::create_dir_all(staging).await?;
        // A whole database and config: private, as backups are.
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&upload)
            .await?;
        while let Some(chunk) = field.chunk().await.map_err(std::io::Error::other)? {
            file.write_all(&chunk).await?;
        }
        file.sync_all().await
    }
    .await;
    match written {
        Ok(()) => Ok(upload),
        Err(error) => {
            let _ = tokio::fs::remove_file(&upload).await;
            Err(format!("Upload failed: {error}"))
        }
    }
}

/// Restores an uploaded backup: the first file of the form, a `.zip`.
pub async fn restore_upload(State(api): State<ApiState>, mut form: Multipart) -> Response {
    let upload = match receive_upload(&mut form, api.folders.restore_staging()).await {
        Ok(upload) => upload,
        Err(error) => return refused(error),
    };
    let response = restore_file(&api, upload.clone()).await;
    let _ = tokio::fs::remove_file(&upload).await;
    response
}
