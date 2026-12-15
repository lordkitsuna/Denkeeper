//! `/api/v5/system/backup` (upstream's v5 `BackupController`; D60): the
//! backups on disk and deleting one. Backups are made by the `Backup`
//! command.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use sonarr_api::BackupResource;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::backup::{self, Backup};

async fn backups(api: &ApiState) -> Result<(std::path::PathBuf, Vec<Backup>), ApiError> {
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
